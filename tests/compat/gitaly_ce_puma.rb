# Host the original Rails application for one browser test, using a process-local Gitaly address.
require 'puma'
require 'rack/static'
require 'timeout'

project = Project.find_by_full_path(ENV.fetch('FORGE_TEST_PROJECT'))
raise 'expected the designated private project' unless project&.private? && project.id == Integer(ENV.fetch('FORGE_TEST_PROJECT_ID'))

settings = Gitlab.config.repositories.storages[project.repository.raw_repository.storage]
unless ENV['FORGE_TEST_STOCK_GITALY'] == '1'
  settings['gitaly_address'] = ENV.fetch('FORGE_TEST_GITALY')
  settings['gitaly_token'] = File.read(ENV.fetch('FORGE_TEST_GITALY_TOKEN_FILE')).strip
end
Gitlab::GitalyClient.clear_stubs!

if ENV['FORGE_TEST_PROFILE_SOCKET'].present?
  actor = User.find_by!(username: ENV.fetch('FORGE_TEST_OWNER'))
  raise 'profile fixture identity mismatch' unless actor.id == Integer(ENV.fetch('FORGE_TEST_PROFILE_ID'))

  require_relative 'profile_bridge'
  ForgeCeProfile.install(socket: ENV.fetch('FORGE_TEST_PROFILE_SOCKET'), user_id: actor.id)
  before = [actor.bio, actor.private_profile?]
  stale = { 'bio' => { before: "stale-#{SecureRandom.hex(8)}", after: 'must not be published' } }
  raise 'profile writer accepted another identity' unless ForgeCeProfile.update(9_000_000_000, stale) == 'invalid'
  raise 'profile writer accepted a stale value' unless ForgeCeProfile.update(actor.id, stale) == 'conflict'
  invalid = { 'pronouns' => { before: actor.pronouns, after: 'x' * 51 } }
  raise 'profile writer accepted invalid length' unless ForgeCeProfile.update(actor.id, invalid) == 'invalid'
  toggle = { before: before[1], after: !before[1] }
  raise 'stale details accepted with a privacy change' unless ForgeCeProfile.update(actor.id, stale, private_profile: toggle) == 'conflict'
  stale_toggle = { before: !before[1], after: before[1] }
  bio = { 'bio' => { before: before[0], after: 'must not be published' } }
  raise 'stale privacy accepted with valid details' unless ForgeCeProfile.update(actor.id, bio, private_profile: stale_toggle) == 'conflict'
  raise 'refused profile writes changed its value' unless [actor.reload.bio, actor.private_profile?] == before
end

profile_status = ENV['FORGE_TEST_PROFILE_STATUS_ID'].present?
if profile_status
  actor = User.find_by!(username: ENV.fetch('FORGE_TEST_OWNER'))
  raise 'profile status fixture identity mismatch' unless actor.id == Integer(ENV.fetch('FORGE_TEST_PROFILE_STATUS_ID'))
  raise 'profile status fixture must start clear' if UserStatus.exists?(actor.id)

  require_relative 'profile_status_bridge'
  ForgeCeProfileStatus.install(library: ENV.fetch('FORGE_TEST_PROFILE_STATUS_LIB'), user_id: actor.id)
  operations = []
  ForgeCeProfileStatus.observe(->(operation) { operations << operation }) do
    UserStatus.transaction do
      Users::SetStatusService.new(actor, message: 'Rollback status QA', availability: 'busy').execute
      raise 'status insert probe bypassed Rust' unless operations == [:insert] &&
        UserStatus.find(actor.id).message == 'Rollback status QA'

      UserStatus.transaction(requires_new: true) do
        Users::SetStatusService.new(User.find(actor.id), message: 'Status savepoint QA').execute
        raise 'status update probe bypassed Rust' unless operations == %i[insert update] &&
          UserStatus.find(actor.id).message == 'Status savepoint QA'
        raise ActiveRecord::Rollback
      end
      raise 'status update escaped its savepoint' unless UserStatus.find(actor.id).message == 'Rollback status QA'

      UserStatus.transaction(requires_new: true) do
        Users::SetStatusService.new(User.find(actor.id), {}).execute
        raise 'status delete probe bypassed Rust' unless operations == %i[insert update delete] && !UserStatus.exists?(actor.id)
        raise ActiveRecord::Rollback
      end
      raise 'status delete escaped its savepoint' unless UserStatus.exists?(actor.id)
      raise ActiveRecord::Rollback
    end
  end
  raise 'status insert escaped the outer transaction' if UserStatus.exists?(actor.id)
end

if ENV['FORGE_TEST_PROFILE_SSH_KEY_ID'].present?
  actor = User.find_by!(username: ENV.fetch('FORGE_TEST_OWNER'))
  key = actor.keys.find(Integer(ENV.fetch('FORGE_TEST_PROFILE_SSH_KEY_ID')))
  raise 'expected a personal authentication key for the fixture' unless key.instance_of?(Key) && key.auth?

  require_relative 'profile_ssh_key_bridge'
  ForgeCeProfileSshKey.install(library: ENV.fetch('FORGE_TEST_PROFILE_SSH_KEY_LIB'), user_id: actor.id, key_id: key.id)
  original = key.attributes
  probe = {}
  Key.transaction do
    ForgeCeProfileSshKey.with_scope(probe) do
      count = Key._delete_record('id' => key.id)
      unless count == 1 && probe['forge.ce_profile_ssh_key_delete'] == 'rust' && !Key.exists?(key.id)
        raise 'SSH key delete probe bypassed Rust or left the selected key'
      end
    end
    raise ActiveRecord::Rollback
  end
  raise 'SSH key delete changed the rolled-back row' unless key.reload.attributes == original

  Key.transaction do
    raise 'authentication key did not select Rust' unless ForgeCeProfileSshKey.selected?(actor, key.id)
    raise 'could not update disposable key usage' unless key.update_columns(usage_type: :signing)
    todo = Todo.create!(target: key, user: actor, author: actor, organization: actor.organization,
      action: Todo::SSH_KEY_EXPIRING_SOON)

    rejected = {}
    begin
      Key.transaction(requires_new: true) do
        ForgeCeProfileSshKey.with_scope(rejected) { Keys::DestroyService.new(actor).execute(Key.find(key.id)) }
        raise 'scoped SSH key delete did not abort'
      end
    rescue ActiveRecord::RecordNotFound
      raise 'scoped SSH key deletion changed state' unless rejected.empty? && Key.exists?(key.id) && Todo.exists?(todo.id)
    end
    raise 'signing key selected Rust' if ForgeCeProfileSshKey.selected?(actor, key.id)
    Keys::DestroyService.new(actor).execute(Key.find(key.id))
    raise 'stock signing key delete did not run' if Key.exists?(key.id) || Todo.exists?(todo.id)

    raise ActiveRecord::Rollback
  end
  raise 'SSH key usage probe escaped its transaction' unless key.reload.attributes == original
end

source_deletion = ENV['FORGE_TEST_SOURCE_DELETE'].presence
if ENV['FORGE_TEST_MERGE_ID'].present?
  merge = project.merge_requests.find(Integer(ENV.fetch('FORGE_TEST_MERGE_ID')))
  if source_deletion
    raise 'source deletion requires an isolated same-project fixture' unless %w[current stale].include?(source_deletion) &&
      merge.source_project_id == project.id && merge.source_branch.start_with?('forge-delete-')

    # Keep the original background worker and its arguments. The isolated
    # process runs it after MergeWorker so the test can order a real Git push.
    MergeRequests::DeleteSourceBranchWorker.singleton_class.prepend(Module.new do
      define_method(:perform_async) do |*arguments|
        return super(*arguments) unless arguments.first == merge.id

        Thread.current[:forge_lab_source_delete_job] = arguments
        SecureRandom.hex(12)
      end
    end)
  end
  # Route just the fixture's usual MergeWorker through this process-local Gitaly
  # configuration. Production queues and existing workers keep their own settings.
  MergeRequest.prepend(Module.new do
    define_method(:merge_async) do |user_id, params|
      return super(user_id, params) unless id == merge.id

      worker = MergeWorker.new
      worker.jid = SecureRandom.hex(12)
      update_merge_jid(worker.jid)
      worker.perform(id, user_id, params.to_h)
      if source_deletion && (job = Thread.current[:forge_lab_source_delete_job])
        Thread.current[:forge_lab_source_delete_job] = nil
        if source_deletion == 'stale'
          Timeout.timeout(30) do
            while project.repository.raw_repository.find_branch(merge.source_branch)&.dereferenced_target&.id == job[1]
              sleep 0.1
            end
          end
        end
        MergeRequests::DeleteSourceBranchWorker.new.perform(*job)
        Thread.current[:forge_lab_source_delete_ran] = true
      end
      expire_etag_cache
    end
  end)
end

create_issues = ENV['FORGE_TEST_WORK_ITEM_CREATE'] == '1'
create_comments = ENV['FORGE_TEST_WORK_ITEM_COMMENT'] == '1'
manage_comments = ENV['FORGE_TEST_WORK_ITEM_COMMENT_MANAGE'] == '1'
item_id = ENV['FORGE_TEST_WORK_ITEM_ID'].presence
merge_request_comment_id = ENV['FORGE_TEST_MERGE_REQUEST_COMMENT_ID'].presence
manage_merge_request_comments = ENV['FORGE_TEST_MERGE_REQUEST_COMMENT_MANAGE'] == '1'
resolve_merge_request_discussions = ENV['FORGE_TEST_MERGE_REQUEST_DISCUSSION_RESOLUTION'] == '1'
create_diff_comments = ENV['FORGE_TEST_MERGE_REQUEST_DIFF_COMMENT'] == '1'
manage_diff_comments = ENV['FORGE_TEST_MERGE_REQUEST_DIFF_COMMENT_MANAGE'] == '1'
manage_drafts = ENV['FORGE_TEST_MERGE_REQUEST_DRAFTS'] == '1'
manage_metadata = ENV['FORGE_TEST_MERGE_REQUEST_METADATA'] == '1'
manage_mr_state = ENV['FORGE_TEST_MERGE_REQUEST_STATE'] == '1'
create_mr_ref = ENV['FORGE_TEST_MERGE_REQUEST_CREATE_PROBE'].presence
create_mr_target_id = ENV['FORGE_TEST_MERGE_REQUEST_TARGET_ID'].presence
if item_id || create_issues || create_comments || manage_comments || merge_request_comment_id || create_mr_ref
  require_relative 'work_item_bridge'
  actor = User.find_by!(username: ENV.fetch('FORGE_TEST_OWNER'))
  ForgeCeWorkItems.install(library: ENV.fetch('FORGE_TEST_WORK_ITEM_LIB'), project_id: project.id,
    item_id: item_id, actor_id: actor.id, create_issues: create_issues, create_comments: create_comments,
    manage_comments: manage_comments, merge_request_id: merge_request_comment_id,
    manage_merge_request_comments: manage_merge_request_comments,
    resolve_merge_request_discussions: resolve_merge_request_discussions,
    create_merge_request_diff_comments: create_diff_comments, manage_merge_request_diff_comments: manage_diff_comments,
    manage_merge_request_drafts: manage_drafts, manage_merge_request_metadata: manage_metadata,
    create_merge_requests: create_mr_ref.present?, manage_merge_request_state: manage_mr_state,
    merge_request_target_project_id: create_mr_target_id)
end

if create_mr_ref
  target = create_mr_target_id ? Project.find(Integer(create_mr_target_id)) : project
  raise 'expected a private merge request target' unless target.private?
  inserted = nil
  MergeRequest.transaction do
    ForgeCeWorkItems.with_scope(:merge_request_create) do |scope|
      candidate = MergeRequests::CreateService.new(project: project, current_user: actor,
        params: { source_branch: create_mr_ref, target_project: target, target_branch: target.default_branch,
          title: 'Rollback MR creation QA' }).execute
      inserted = scope.inserted_id
      unless candidate.persisted? && candidate.id == inserted && scope.writes == 1 &&
          candidate.source_project_id == project.id && candidate.target_project_id == target.id
        raise "MR creation bypassed Rust: #{candidate.errors.full_messages}"
      end
    end
    raise ActiveRecord::Rollback
  end
  raise 'MR creation escaped its transaction' if MergeRequest.exists?(inserted)
end

if merge_request_comment_id
  merge_request = project.merge_requests.find(Integer(merge_request_comment_id))
  raise 'fixture owner cannot comment on the merge request' unless Ability.allowed?(actor, :create_note, merge_request)

  generated_id = nil
  Note.transaction do
    ForgeCeWorkItems.with_scope(:merge_request_comment) do |scope|
      created = Notes::CreateService.new(project, actor, noteable: merge_request, note: 'Rollback MR comment QA').execute
      unless scope.writes == 1 && scope.inserted_id == created.id && created.reload.noteable_id == merge_request.id
        raise 'merge request comment probe bypassed Rust'
      end
      generated_id = created.id
    end
    raise ActiveRecord::Rollback
  end
  raise 'merge request comment insert escaped the enclosing Rails transaction' if Note.exists?(generated_id)
end

if manage_metadata
  before = merge_request.title
  before_draft = merge_request[:draft]
  before_lock = merge_request.discussion_locked
  before_milestone = merge_request.milestone_id
  draft_title = 'Draft: Rollback merge request metadata QA'
  MergeRequest.transaction do
    first = MergeRequest.find(merge_request.id)
    stale = MergeRequest.find(merge_request.id)
    ForgeCeWorkItems.with_scope(:merge_request_metadata) do |scope|
      first.update!(title: draft_title)
      unless scope.writes == 1 && first.reload.title == draft_title && first[:draft]
        raise 'MR draft metadata update bypassed Rust'
      end

      begin
        stale.update!(title: 'Stale merge request metadata QA')
        raise 'MR metadata accepted a stale update'
      rescue ActiveRecord::StaleObjectError
        raise 'stale metadata overwrote the newer draft' unless scope.writes == 1 && first.reload.title == draft_title && first[:draft]
      end
      version = first.lock_version
      locked = !first.discussion_locked?
      first.update!(discussion_locked: locked)
      unless scope.writes == 2 && first.reload.discussion_locked? == locked && first.lock_version == version
        raise 'MR discussion lock probe bypassed Rust or changed the text lock version'
      end
      milestone = project.milestones.create!(title: "Rollback MR milestone #{SecureRandom.hex(4)}")
      first.update!(milestone: milestone)
      unless scope.writes == 3 && first.reload.milestone_id == milestone.id && first.lock_version == version
        raise 'MR milestone probe bypassed Rust or changed the text lock version'
      end
    end
    raise ActiveRecord::Rollback
  end
  unless merge_request.reload.title == before && merge_request[:draft] == before_draft &&
      merge_request.discussion_locked == before_lock && merge_request.milestone_id == before_milestone
    raise 'MR metadata update escaped the outer transaction'
  end

  subscription_key = ForgeCeWorkItems.merge_request_subscription_keys
  original_subscription = Subscription.find_by(subscription_key)&.attributes
  Subscription.transaction do
    Subscription.find_by(subscription_key)&.destroy!
    ForgeCeWorkItems.with_scope(:merge_request_subscription) do |scope|
      merge_request.set_subscription(actor, true, project)
      created = Subscription.find_by!(subscription_key)
      unless scope.writes == 1 && scope.inserted_id == created.id && created.subscribed?
        raise 'MR subscription insert probe bypassed Rust'
      end

      merge_request.set_subscription(actor, false, project)
      unless scope.writes == 2 && created.reload.subscribed == false
        raise 'MR subscription update probe bypassed Rust'
      end
    end
    raise ActiveRecord::Rollback
  end
  unless Subscription.find_by(subscription_key)&.attributes == original_subscription
    raise 'MR subscription writes escaped the outer transaction'
  end

  original_assignees = merge_request.merge_request_assignees.order(:id).map(&:attributes)
  MergeRequest.transaction do
    first = MergeRequest.find(merge_request.id)
    first.update!(assignee_ids: [])
    row = nil
    ForgeCeWorkItems.with_scope(:merge_request_assignee) do |scope|
      first.update!(assignee_ids: [actor.id])
      row = first.reload.merge_request_assignees.sole
      unless scope.writes == 1 && scope.inserted_id == row.id && row.user_id == actor.id && row.project_id == project.id
        raise 'MR assignee insert probe bypassed Rust'
      end
    end

    ForgeCeWorkItems.with_scope(:merge_request_assignee) do |scope|
      narrowed = first.association(:merge_request_assignees).scope.where(user_id: actor.id).where.not(id: row.id)
      unless narrowed.delete_all.zero? && scope.deleted_link_ids.nil? && first.reload.merge_request_assignees.exists?(row.id)
        raise 'MR assignee removal did not preserve a relation with additional predicates'
      end
    end

    MergeRequest.transaction(requires_new: true) do
      ForgeCeWorkItems.with_scope(:merge_request_assignee) do |scope|
        first.update!(assignee_ids: [])
        unless scope.deleted_link_ids == [actor.id] && first.assignees.empty? &&
            first.reload.merge_request_assignees.empty?
          raise 'MR assignee removal probe bypassed Rust or left an association entry'
        end
      end
      raise ActiveRecord::Rollback
    end
    unless first.reload.merge_request_assignees.sole.attributes == row.attributes
      raise 'MR assignee removal escaped the savepoint'
    end
    raise ActiveRecord::Rollback
  end
  unless merge_request.reload.merge_request_assignees.order(:id).map(&:attributes) == original_assignees
    raise 'MR assignee changes escaped the outer transaction'
  end

  original_reviewers = merge_request.merge_request_reviewers.order(:id).map(&:attributes)
  MergeRequest.transaction do
    first = MergeRequest.find(merge_request.id)
    first.update!(reviewer_ids: [])
    ForgeCeWorkItems.with_scope(:merge_request_reviewer) do |scope|
      first.update!(reviewer_ids: [actor.id])
      row = first.reload.merge_request_reviewers.sole
      unless scope.writes == 1 && scope.inserted_id == row.id && row.user_id == actor.id &&
          row.project_id == project.id && row.unreviewed? && row.created_at && row.updated_at
        raise 'MR reviewer probe bypassed Rust or returned unexpected join fields'
      end
    end

    first.update!(reviewer_ids: [])
    row = nil
    ForgeCeWorkItems.with_scope(:merge_request_reviewer) do |scope|
      row = MergeRequestReviewer.create!(merge_request: first, reviewer: actor, state: :reviewed)
      unless scope.writes.zero? && row.reload.reviewed?
        raise 'MR reviewer insert coerced a non-initial review state'
      end
    end

    keys = { 'merge_request_id' => first.id, 'user_id' => actor.id, 'project_id' => 0 }
    count = ForgeCeWorkItems.delete_merge_request_link(first.association(:merge_request_reviewers).scope, keys,
      ForgeCeWorkItems.writer('forge_delete_merge_request_reviewer'), 'Rejected reviewer project scope')
    unless count.zero? && first.reload.merge_request_reviewers.exists?(row.id)
      raise 'Rust reviewer removal accepted the wrong project'
    end

    ForgeCeWorkItems.with_scope(:merge_request_reviewer) do |scope|
      narrowed = first.association(:merge_request_reviewers).scope.where(user_id: actor.id).where.not(id: row.id)
      unless narrowed.delete_all.zero? && scope.deleted_link_ids.nil? && first.reload.merge_request_reviewers.exists?(row.id)
        raise 'MR reviewer removal did not preserve an additional relation predicate'
      end
    end

    MergeRequest.transaction(requires_new: true) do
      ForgeCeWorkItems.with_scope(:merge_request_reviewer) do |scope|
        first.update!(reviewer_ids: [])
        unless scope.deleted_link_ids == [actor.id] && first.reviewers.empty? &&
            first.reload.merge_request_reviewers.empty?
          raise 'MR reviewer removal bypassed Rust or left a reviewer link'
        end
      end
      raise ActiveRecord::Rollback
    end
    unless first.reload.merge_request_reviewers.sole.attributes == row.attributes
      raise 'MR reviewer removal escaped the savepoint or changed the restored review state'
    end
    raise ActiveRecord::Rollback
  end
  unless merge_request.reload.merge_request_reviewers.order(:id).map(&:attributes) == original_reviewers
    raise 'MR reviewer changes escaped the outer transaction'
  end

  original_labels = merge_request.label_links.order(:id).map(&:attributes)
  created_label_ids = []
  MergeRequest.transaction do
    label_attributes = { title: "Rollback label #{SecureRandom.hex(6)}", color: '#aa4465' }
    parent = project.group
    label = if parent
              raise 'fixture namespace has the wrong immediate parent' unless project.project_namespace.parent_id == parent.id

              GroupLabel.create!(group: parent.root_ancestor, **label_attributes)
            else
              ProjectLabel.create!(project: project, **label_attributes)
            end
    created_label_ids << label.id
    first = MergeRequest.find(merge_request.id)
    row = nil
    ForgeCeWorkItems.with_scope(:merge_request_label) do |scope|
      first.label_ids = first.label_ids | [label.id]
      row = first.reload.label_links.where(label_id: label.id).sole
      unless scope.writes == 1 && scope.inserted_id == row.id && row.target_type == 'MergeRequest' &&
          row.target_id == first.id && row.namespace_id == project.project_namespace_id && row.created_at && row.updated_at
        raise 'MR label probe bypassed Rust or returned unexpected join fields'
      end
    end

    ForgeCeWorkItems.with_scope(:merge_request_label) do |scope|
      narrowed = first.association(:label_links).scope.where(label_id: label.id).where.not(id: row.id)
      unless narrowed.delete_all.zero? && scope.deleted_link_ids.nil? && first.reload.label_links.exists?(row.id)
        raise 'MR label removal did not preserve an additional predicate'
      end
    end

    MergeRequest.transaction(requires_new: true) do
      ForgeCeWorkItems.with_scope(:merge_request_label) do |scope|
        first.label_ids = first.label_ids - [label.id]
        unless scope.deleted_link_ids == [label.id] && first.labels.none? { |item| item.id == label.id } &&
            !first.reload.label_links.exists?(row.id)
          raise 'MR label removal bypassed Rust or left the association entry'
        end
      end
      raise ActiveRecord::Rollback
    end
    unless first.reload.label_links.find(row.id).attributes == row.attributes
      raise 'MR label removal escaped the savepoint'
    end

    other = ProjectLabel.create!(project: project, title: "Bulk rollback label #{SecureRandom.hex(6)}", color: '#476ca0')
    created_label_ids << other.id
    first.label_ids = first.label_ids | created_label_ids
    links = first.label_links.where(label_id: created_label_ids).order(:id).map(&:attributes)
    MergeRequest.transaction(requires_new: true) do
      ForgeCeWorkItems.with_scope(:merge_request_label) do |scope|
        first.label_ids = first.label_ids - created_label_ids
        unless scope.deleted_link_ids&.sort == created_label_ids.sort && (first.label_ids & created_label_ids).empty? &&
            !first.reload.label_links.exists?(label_id: created_label_ids)
          raise 'MR bulk label removal bypassed Rust or left a selected link'
        end
      end
      raise ActiveRecord::Rollback
    end
    unless first.reload.label_links.where(label_id: created_label_ids).order(:id).map(&:attributes) == links
      raise 'MR bulk label removal escaped the savepoint'
    end

    if project.full_path.start_with?('mr-all-ancestor-label-qa-')
      sibling = parent.parent.children.find_by!(path: 'project-sibling')
      unrelated = GroupLabel.find_by!(group: sibling, title: 'Unrelated sibling label')
      if parent.traversal_ids.length < 3 || parent.traversal_ids.include?(sibling.id)
        raise 'expected a nested namespace lineage with an unrelated sibling'
      end
      values = [unrelated.id, first.id, 'MergeRequest', project.project_namespace_id]
      columns = ForgeCeWorkItems::MERGE_REQUEST_LABEL_KEYS
      binds = columns.zip(values).map do |column, value|
        ActiveRecord::Relation::QueryAttribute.new(column, value, LabelLink.type_for_attribute(column))
      end
      insert = ForgeCeWorkItems.writer('forge_create_merge_request_label_link')
      delete = ForgeCeWorkItems.writer('forge_delete_merge_request_label_link')
      LabelLink.with_connection do |connection|
        count = ForgeCeWorkItems.execute(insert, (1 << columns.length) - 1) do |sql|
          connection.exec_query(sql, 'Rejected sibling label link create', binds).rows.length
        end
        raise 'Rust inserted an unrelated sibling label' unless count.zero?

        first.label_ids = first.label_ids | [unrelated.id]
        count = ForgeCeWorkItems.execute(delete, 0) do |sql|
          connection.delete(sql, 'Rejected sibling label link deletion', binds)
        end
        unless count.zero? && first.reload.label_links.exists?(label_id: unrelated.id)
          raise 'Rust deleted an unrelated sibling label'
        end

        ids = [label.id, unrelated.id]
        array = ActiveRecord::ConnectionAdapters::PostgreSQL::OID::Array.new(LabelLink.type_for_attribute('label_id'))
        mixed = [ActiveRecord::Relation::QueryAttribute.new('label_id', ids, array), *binds.drop(1)]
        count = ForgeCeWorkItems.execute(delete, 1) do |sql|
          connection.delete(sql, 'Rejected mixed-scope bulk label link deletion', mixed)
        end
        unless count.zero? && first.reload.label_links.where(label_id: ids).pluck(:label_id).sort == ids.sort
          raise 'Rust partially deleted a mixed-scope label batch'
        end
      end
    end
    raise ActiveRecord::Rollback
  end
  if Label.exists?(id: created_label_ids) || merge_request.reload.label_links.order(:id).map(&:attributes) != original_labels
    raise 'MR label link escaped the outer transaction'
  end
end

if manage_mr_state
  states = MergeRequest.available_states
  raise 'expected opened merge request fixture' unless merge_request.open?

  MergeRequest.transaction do
    stale = MergeRequest.find(merge_request.id)
    ForgeCeWorkItems.with_scope(:close, merge_request: merge_request) do |scope|
      merge_request.update!(state_id: states.fetch(:closed))
      unless scope.writes == 1 && merge_request.reload.closed?
        raise "close probe bypassed Rust: writes=#{scope.writes}, state=#{merge_request.state}"
      end
    end
    ForgeCeWorkItems.with_scope(:close, merge_request: stale) do |scope|
      begin
        stale.update!(state_id: states.fetch(:closed))
        raise 'state update accepted a stale state'
      rescue ActiveRecord::StaleObjectError
        raise 'stale state update changed a record' unless scope.writes.zero?
      end
    end

    MergeRequest.transaction(requires_new: true) do
      ForgeCeWorkItems.with_scope(:reopen, merge_request: merge_request) do |scope|
        merge_request.update!(state_id: states.fetch(:opened))
        raise 'reopen probe bypassed Rust' unless scope.writes == 1 && merge_request.reload.open?
      end
      raise ActiveRecord::Rollback
    end
    raise 'reopen escaped its savepoint' unless merge_request.reload.closed?
    raise ActiveRecord::Rollback
  end
  raise 'close escaped its transaction' unless merge_request.reload.open?
end

if manage_drafts
  draft_id = review_id = published_id = nil
  DraftNote.transaction do
    draft = ForgeCeWorkItems.with_scope(:draft_create) do |scope|
      created = DraftNotes::CreateService.new(merge_request, actor, note: 'Rollback draft QA').execute
      raise 'draft create bypassed Rust' unless scope.writes == 1 && scope.inserted_id == created.id

      created
    end
    draft_id = draft.id
    DraftNote.transaction(requires_new: true) do
      ForgeCeWorkItems.with_scope(:draft_update, note: draft) do |scope|
        draft.update!(note: 'Edited rollback draft QA')
        raise 'draft update bypassed Rust' unless scope.writes == 1 && draft.reload.note == 'Edited rollback draft QA'
      end
      raise ActiveRecord::Rollback
    end
    raise 'draft edit escaped the savepoint' unless draft.reload.note == 'Rollback draft QA'

    DraftNote.transaction(requires_new: true) do
      ForgeCeWorkItems.with_scope(:draft_delete, note: draft) do |scope|
        DraftNotes::DestroyService.new(merge_request, actor).execute(draft)
        raise 'draft delete bypassed Rust' unless scope.writes == 1 && !DraftNote.exists?(draft_id)
      end
      raise ActiveRecord::Rollback
    end
    draft = DraftNote.find(draft_id)
    ForgeCeWorkItems.with_scope(:draft_publish) do |scope|
      result = DraftNotes::PublishService.new(merge_request, actor, defer_notifications: true).execute
      raise "draft publish bypassed Rust (#{result[:status]}: #{scope.writes})" unless result[:status] == :success && scope.writes == 1

      review_id = result.fetch(:review_id)
      published_id = Note.find_by!(review_id: review_id, author_id: actor.id, note: draft.note).id
      raise 'published draft still exists' if DraftNote.exists?(draft_id)
    end
    raise ActiveRecord::Rollback
  end
  raise 'draft change escaped the outer transaction' if DraftNote.exists?(draft_id) ||
    Review.exists?(review_id) || Note.exists?(published_id)
end

if create_diff_comments || manage_diff_comments
  diff_file = merge_request.diffs.diff_files.find { |diff| diff.file_path == 'CONFIG.md' }
  raise 'expected the designated text diff' unless diff_file

  range = %w[start end].zip([1, 3]).to_h do |boundary, number|
    line = diff_file.diff_lines.find { |candidate| candidate.new_line == number }
    raise 'expected an added fixture line' unless line&.added?

    [boundary, { 'line_code' => diff_file.line_code(line), 'type' => 'new', 'new_line' => number }]
  end
  diff_file_position = {
    position_type: 'file', new_path: 'CONFIG.md', old_path: 'CONFIG.md',
    base_sha: merge_request.diff_refs.base_sha, start_sha: merge_request.diff_refs.start_sha,
    head_sha: merge_request.diff_refs.head_sha
  }
  diff_positions = [
    diff_file_position.merge(position_type: 'text', new_line: 3, line_range: range),
    diff_file_position
  ]
end

if create_diff_comments
  diff_positions.each do |position|
    probe_id = nil
    Note.transaction do
      ForgeCeWorkItems.with_scope(:merge_request_comment) do |scope|
        probe = Notes::CreateService.new(project, actor, noteable: merge_request, type: 'DiffNote',
          position: position, note: 'Rollback diff note QA').execute
        unless scope.writes == 1 && scope.inserted_id == probe.id
          raise "diff note insert probe bypassed Rust: #{probe.errors.full_messages.join(', ')}"
        end
        probe.reload
        stored = probe.position
        expected = position[:position_type] == 'file' ? stored.on_file? && probe.line_code.nil? : stored.multiline?
        raise 'diff note insert did not preserve the fixture position' unless expected

        probe_id = probe.id
      end
      raise ActiveRecord::Rollback
    end
    raise 'diff note insert escaped the enclosing Rails transaction' if Note.exists?(probe_id)
  end
end

if resolve_merge_request_discussions
  verify_discussion_savepoints = lambda do |probe|
    discussion = probe.discussion
    unless discussion.to_be_resolved? && discussion.can_resolve?(actor) &&
        ForgeCeWorkItems.discussion_selected?(discussion, actor)
      raise 'invalid merge request discussion fixture'
    end
    expected = discussion.notes.size

    Note.transaction(requires_new: true) do
      ForgeCeWorkItems.with_scope(:merge_request_discussion_resolve, discussion: discussion) do |scope|
        discussion.resolve!(actor)
        unless scope.writes == expected && probe.reload.resolved_by_id == actor.id
          raise 'discussion resolve probe bypassed Rust'
        end
      end
      raise ActiveRecord::Rollback
    end
    raise 'discussion resolution escaped the savepoint' if probe.reload.resolved?
    probe.discussion.resolve!(actor)

    Note.transaction(requires_new: true) do
      current = probe.reload.discussion
      ForgeCeWorkItems.with_scope(:merge_request_discussion_reopen, discussion: current) do |scope|
        current.unresolve!
        raise 'discussion reopen probe bypassed Rust' unless scope.writes == expected && !probe.reload.resolved?
      end
      raise ActiveRecord::Rollback
    end
    raise 'discussion reopen escaped the savepoint' unless probe.reload.resolved_by_id == actor.id
  end

  probe_id = nil
  Note.transaction do
    probe = Notes::CreateService.new(project, actor, noteable: merge_request, type: 'DiscussionNote',
      note: 'Rollback thread QA').execute
    probe_id = probe.id
    verify_discussion_savepoints.call(probe)
    raise ActiveRecord::Rollback
  end
  raise 'discussion fixture escaped the enclosing transaction' if Note.exists?(probe_id)

  if ENV['FORGE_TEST_DIFF_DISCUSSION_PROBE'].present?
    diff_note = DiffNote.find_by!(id: Integer(ENV.fetch('FORGE_TEST_DIFF_DISCUSSION_PROBE')), project_id: project.id,
      noteable_type: 'MergeRequest', noteable_id: merge_request.id, author_id: actor.id)
    Note.transaction do
      verify_discussion_savepoints.call(diff_note)
      raise ActiveRecord::Rollback
    end
    raise 'diff discussion fixture changed on startup' if diff_note.reload.resolved?
  end
end

if create_issues
  raise 'fixture owner cannot create work items' unless Ability.allowed?(actor, :create_work_item, project)

  type = ::WorkItems::TypesFramework::Provider.new(project).find_by_base_type('issue')
  generated_id = nil
  WorkItem.transaction do
    ForgeCeWorkItems.with_scope(:create) do |scope|
      created = WorkItem.create!(project: project, author: actor, work_item_type: type,
        title: "Rollback create QA #{SecureRandom.hex(8)}")
      unless scope.writes == 1 && created.id.present? && created.iid.present? && created.reload.project_id == project.id
        raise 'work item create probe bypassed Rust'
      end
      generated_id = created.id
    end
    raise ActiveRecord::Rollback
  end
  raise 'work item insert escaped the enclosing Rails transaction' if WorkItem.exists?(generated_id)
end

if item_id
  item = WorkItem.find_by!(project_id: project.id, id: Integer(item_id))
  raise 'fixture owner cannot edit the work item' unless Ability.allowed?(actor, :update_work_item, item)

  original = [item.title, item.description, item.lock_version, item.state_id, item.closed_at, item.closed_by_id,
    item.confidential?, item.discussion_locked]
  stale = WorkItem.find(item.id)
  WorkItem.transaction do
    ForgeCeWorkItems.with_scope do |scope|
      item.update!(title: "Rollback QA #{SecureRandom.hex(8)}", description: 'Rollback fixture')
      raise 'work item probe bypassed Rust' unless scope.writes == 1

      begin
        stale.update!(description: 'This stale update must be refused')
        raise 'work item accepted a stale lock version'
      rescue ActiveRecord::StaleObjectError
        raise 'stale write changed another version' unless item.reload.description == 'Rollback fixture'
      end
      confidential = !item.confidential?
      locked = !item.discussion_locked?
      item.update!(confidential: confidential, discussion_locked: locked)
      unless scope.writes == 2 && item.reload.confidential? == confidential && item.discussion_locked? == locked
        raise 'work item flag update probe bypassed Rust'
      end
      item.close(actor)
      unless scope.writes == 3 && item.reload.closed? && item.closed_by_id == actor.id
        raise 'work item state probe bypassed Rust'
      end
      raise ActiveRecord::Rollback
    end
  end
  item.reload
  unless [item.title, item.description, item.lock_version, item.state_id, item.closed_at, item.closed_by_id,
    item.confidential?, item.discussion_locked] == original
    raise 'Rust write escaped the enclosing Rails transaction'
  end
end

if create_comments
  raise 'fixture owner cannot comment on the work item' unless Ability.allowed?(actor, :create_note, item)

  [false, true].each do |internal|
    generated_id = nil
    Note.transaction do
      ForgeCeWorkItems.with_scope(:comment) do |scope|
        created = Notes::CreateService.new(project, actor, noteable: item, note: 'Rollback comment QA',
          internal: internal).execute
        unless scope.writes == 1 && scope.inserted_id == created.id && created.reload.noteable_id == item.id &&
            created.confidential? == internal && created.internal? == internal
          raise 'work item comment probe bypassed Rust or changed its visibility'
        end
        generated_id = created.id
      end
      raise ActiveRecord::Rollback
    end
    raise 'comment insert escaped the enclosing Rails transaction' if Note.exists?(generated_id)
  end
end

management_cases = []
if manage_comments
  management_cases << [item, :note_selected?, :comment_update, :comment_delete]
  management_cases << [item, :note_selected?, :comment_update, :comment_delete, { internal: true }]
end
if manage_merge_request_comments
  management_cases << [merge_request, :merge_request_note_selected?, :merge_request_comment_update, :merge_request_comment_delete]
end
if manage_diff_comments
  diff_positions.each do |position|
    management_cases << [merge_request, :merge_request_note_selected?, :merge_request_comment_update, :merge_request_comment_delete,
      { type: 'DiffNote', position: position }]
  end
end
management_cases.each do |noteable, selection, update_scope, delete_scope, extra|
  probe_id = nil
  Note.transaction do
    params = { noteable: noteable, note: 'Original rollback comment QA' }.merge(extra || {})
    probe = Notes::CreateService.new(project, actor, params).execute
    probe_id = probe.id
    raise 'invalid comment mutation fixture' unless ForgeCeWorkItems.public_send(selection, probe)
    position = probe.position
    visibility = [probe.internal?, probe.confidential?]

    Note.transaction(requires_new: true) do
      ForgeCeWorkItems.with_scope(update_scope, note: probe) do |scope|
        Notes::UpdateService.new(project, actor, note: 'Uncommitted Rust comment QA').execute(probe)
        stored = Note.find(probe_id)
        unless scope.writes == 1 && stored.note == 'Uncommitted Rust comment QA' && stored.position == position
          raise 'comment update probe bypassed Rust'
        end
        raise 'comment update changed its visibility' unless [stored.internal?, stored.confidential?] == visibility
      end
      raise ActiveRecord::Rollback
    end
    probe = Note.find(probe_id)
    raise 'comment edit escaped the savepoint' unless probe.note == 'Original rollback comment QA'
    raise 'comment edit modified the diff position' unless probe.position == position

    Note.transaction(requires_new: true) do
      ForgeCeWorkItems.with_scope(delete_scope, note: probe) do |scope|
        Notes::DestroyService.new(project, actor).execute(probe)
        raise 'comment delete probe bypassed Rust' unless scope.writes == 1 && !Note.exists?(probe_id)
      end
      raise ActiveRecord::Rollback
    end
    restored = Note.find_by(id: probe_id)
    raise 'comment delete escaped the savepoint' unless restored &&
      [restored.internal?, restored.confidential?] == visibility
    raise ActiveRecord::Rollback
  end
  raise 'comment mutation fixture escaped the enclosing transaction' if Note.exists?(probe_id)
end

log = ENV.fetch('FORGE_TEST_GITALY_LOG')
application = ->(env) do
  offset = File.size(log)
  Thread.current[:forge_lab_source_delete_job] = nil if source_deletion
  Thread.current[:forge_lab_source_delete_ran] = nil if source_deletion
  profile_operations = []
  mr_state_operations = []
  serve = -> do
    if manage_mr_state
      ForgeCeWorkItems.observe_state(->(operation) { mr_state_operations << operation }) { Rails.application.call(env) }
    else
      Rails.application.call(env)
    end
  end
  status, headers, body = if profile_status
    ForgeCeProfileStatus.observe(->(operation) { profile_operations << operation }, &serve)
  else
    serve.call
  end
  native_methods = File.binread(log, nil, offset).scan(/^Resolved (\w+) in Rust$/).flatten.uniq
  headers = headers.merge('x-forge-lab-gitaly' => native_methods.join(','))
  headers['x-forge-lab-source-delete-worker'] = 'performed' if Thread.current[:forge_lab_source_delete_ran]
  headers['x-forge-lab-profile'] = 'rust' if env['forge.ce_profile_write'] == 'rust'
  headers['x-forge-lab-profile-ssh-key-delete'] = 'rust' if env['forge.ce_profile_ssh_key_delete'] == 'rust'
  headers['x-forge-lab-profile-status'] = profile_operations.join(',') unless profile_operations.empty?
  headers['x-forge-lab-work-item'] = 'rust' if env['forge.ce_work_item_write'] == 'rust'
  headers['x-forge-lab-work-item-create'] = 'rust' if env['forge.ce_work_item_create'] == 'rust'
  headers['x-forge-lab-work-item-comment'] = 'rust' if env['forge.ce_work_item_comment'] == 'rust'
  headers['x-forge-lab-comment-update'] = 'rust' if env['forge.ce_work_item_comment_update'] == 'rust'
  headers['x-forge-lab-comment-delete'] = 'rust' if env['forge.ce_work_item_comment_delete'] == 'rust'
  headers['x-forge-lab-merge-request-comment'] = 'rust' if env['forge.ce_merge_request_comment'] == 'rust'
  headers['x-forge-lab-merge-request-diff-comment'] = 'rust' if env['forge.ce_merge_request_diff_comment'] == 'rust'
  headers['x-forge-lab-merge-request-comment-update'] = 'rust' if env['forge.ce_merge_request_comment_update'] == 'rust'
  headers['x-forge-lab-merge-request-comment-delete'] = 'rust' if env['forge.ce_merge_request_comment_delete'] == 'rust'
  headers['x-forge-lab-merge-request-discussion'] = 'rust' if env['forge.ce_merge_request_discussion'] == 'rust'
  headers['x-forge-lab-merge-request-metadata'] = 'rust' if env['forge.ce_merge_request_metadata'] == 'rust'
  if env['forge.ce_merge_request_subscription'] == 'rust'
    headers['x-forge-lab-merge-request-subscription'] = 'rust'
  end
  headers['x-forge-lab-merge-request-assignee'] = 'rust' if env['forge.ce_merge_request_assignee'] == 'rust'
  if env['forge.ce_merge_request_assignee_delete'] == 'rust'
    headers['x-forge-lab-merge-request-assignee-delete'] = 'rust'
  end
  headers['x-forge-lab-merge-request-reviewer'] = 'rust' if env['forge.ce_merge_request_reviewer'] == 'rust'
  if env['forge.ce_merge_request_reviewer_delete'] == 'rust'
    headers['x-forge-lab-merge-request-reviewer-delete'] = 'rust'
  end
  headers['x-forge-lab-merge-request-label'] = 'rust' if env['forge.ce_merge_request_label'] == 'rust'
  if env['forge.ce_merge_request_label_delete'] == 'rust'
    headers['x-forge-lab-merge-request-label-delete'] = 'rust'
  end
  headers['x-forge-lab-merge-request-create'] = 'rust' if env['forge.ce_merge_request_create'] == 'rust'
  headers['x-forge-lab-merge-request-state'] = mr_state_operations.join(',') unless mr_state_operations.empty?
  %w[create update delete publish].each do |action|
    headers["x-forge-lab-draft-#{action}"] = 'rust' if env["forge.ce_draft_#{action}"] == 'rust'
  end
  [status, headers, body]
end
static = Rack::Static.new(application, urls: ['/assets'], root: Rails.root.join('public').to_s)
server = Puma::Server.new(static, nil, min_threads: 1, max_threads: 1)
bind = '127.0.0.1'
server.add_tcp_listener(bind, 0)
server.run
begin
  puts "CE_WEB_ADDRESS=http://#{bind}:#{server.connected_ports.fetch(0)}"
  STDOUT.flush
  STDIN.gets if IO.select([STDIN], nil, nil, 180)
ensure
  server.stop(true)
end
