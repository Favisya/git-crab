# frozen_string_literal: true

require 'fiddle'

module ForgeCeWorkItems
  TEXT_UPDATE_COLUMNS = %w[
    title title_html cached_markdown_version updated_at updated_by_id lock_version
    description description_html last_edited_at last_edited_by_id
  ].freeze
  BOOLEAN_UPDATE_COLUMNS = %w[confidential discussion_locked].freeze
  COLUMNS = (TEXT_UPDATE_COLUMNS + %w[state_id closed_at closed_by_id] + BOOLEAN_UPDATE_COLUMNS).freeze
  CREATE_COLUMNS = %w[
    title description project_id namespace_id author_id iid work_item_type_id
    created_at updated_at namespace_traversal_ids title_html description_html cached_markdown_version
    confidential state_id lock_version updated_by_id
  ].freeze
  CREATE_REQUIRED = %w[title project_id namespace_id author_id iid work_item_type_id].freeze
  MERGE_REQUEST_CREATE_REQUIRED = %w[source_branch target_branch source_project_id target_project_id author_id iid title].freeze
  MERGE_REQUEST_CREATE_COLUMNS = (MERGE_REQUEST_CREATE_REQUIRED + %w[
    description created_at updated_at title_html description_html cached_markdown_version
    updated_by_id state_id lock_version squash draft allow_maintainer_to_push imported_from merge_params
  ]).freeze
  MERGE_REQUEST_METADATA_COLUMNS = (TEXT_UPDATE_COLUMNS + %w[draft discussion_locked milestone_id]).freeze
  MERGE_REQUEST_STATE_COLUMNS = %w[state_id updated_at merge_error merge_jid].freeze
  MERGE_REQUEST_SUBSCRIPTION_KEYS = %w[user_id subscribable_id subscribable_type project_id].freeze
  MERGE_REQUEST_SUBSCRIPTION_INSERT = (MERGE_REQUEST_SUBSCRIPTION_KEYS +
    %w[subscribed created_at updated_at]).freeze
  MERGE_REQUEST_SUBSCRIPTION_UPDATE = %w[subscribed updated_at].freeze
  MERGE_REQUEST_ASSIGNEE_INSERT = %w[merge_request_id user_id project_id created_at].freeze
  MERGE_REQUEST_REVIEWER_INSERT = (MERGE_REQUEST_ASSIGNEE_INSERT + %w[updated_at]).freeze
  MERGE_REQUEST_LABEL_KEYS = %w[label_id target_id target_type namespace_id].freeze
  MERGE_REQUEST_LABEL_INSERT = (MERGE_REQUEST_LABEL_KEYS + %w[created_at updated_at]).freeze
  COMMENT_COLUMNS = %w[
    note noteable_type noteable_id project_id author_id discussion_id created_at updated_at
    note_html cached_markdown_version type confidential internal system namespace_id organization_id
  ].freeze
  COMMENT_REQUIRED = %w[note noteable_type noteable_id project_id author_id discussion_id].freeze
  DIFF_COMMENT_REQUIRED = (COMMENT_REQUIRED + %w[type position original_position]).freeze
  DIFF_COMMENT_COLUMNS = (DIFF_COMMENT_REQUIRED + %w[line_code] + (COMMENT_COLUMNS - DIFF_COMMENT_REQUIRED) +
    %w[change_position]).freeze
  COMMENT_UPDATE_COLUMNS = %w[note note_html cached_markdown_version updated_at last_edited_at updated_by_id].freeze
  COMMENT_SCOPE_COLUMNS = %w[id project_id noteable_id author_id].freeze
  DRAFT_REQUIRED = %w[note merge_request_id author_id project_id].freeze
  DRAFT_COLUMNS = (DRAFT_REQUIRED + %w[note_type internal resolve_discussion]).freeze
  DRAFT_SCOPE_COLUMNS = %w[id project_id merge_request_id author_id].freeze
  DRAFT_POSITION_COLUMNS = %w[discussion_id position original_position change_position commit_id line_code].freeze
  REVIEW_NOTE_COLUMNS = (COMMENT_COLUMNS + %w[review_id]).freeze
  RESOLVE_DISCUSSION = 1
  DIFF_DISCUSSION = 1 << 1
  FILE_DISCUSSION = 1 << 2
  INTERNAL_ISSUE_COMMENT = 1 << 29
  FILE_DIFF_COMMENT = 1 << 30
  SCOPE_KEY = :forge_ce_work_item_update
  OBSERVER_KEY = :forge_ce_merge_request_state_observer
  Scope = Struct.new(:operation, :writes, :inserted_id, :note, :discussion, :merge_request, :deleted_link_ids)

  def self.install(library:, project_id:, actor_id:, item_id: nil, create_issues: false, create_comments: false,
    manage_comments: false, merge_request_id: nil, manage_merge_request_comments: false,
    resolve_merge_request_discussions: false, create_merge_request_diff_comments: false,
    manage_merge_request_diff_comments: false, manage_merge_request_drafts: false,
    manage_merge_request_metadata: false, create_merge_requests: false, manage_merge_request_state: false,
    merge_request_target_project_id: nil)
    @project_id, @actor_id = [project_id, actor_id].map { |id| Integer(id) }
    @item_id = item_id && Integer(item_id)
    @merge_request_id = merge_request_id && Integer(merge_request_id)
    if (manage_merge_request_comments || resolve_merge_request_discussions || create_merge_request_diff_comments ||
        manage_merge_request_diff_comments || manage_merge_request_drafts || manage_merge_request_metadata ||
        manage_merge_request_state) &&
        !@merge_request_id
      raise ArgumentError, 'merge request writes require a selected merge request'
    end
    @library = Fiddle.dlopen(library)
    @update = writer('forge_update_work_item')
    if create_issues
      project = Project.find(@project_id)
      @issue_type_id = ::WorkItems::TypesFramework::Provider.new(project).find_by_base_type('issue').persistable_id
      @create = writer('forge_create_work_item')
      Mutations::WorkItems::Create.prepend(CreateMutation)
    end
    if create_comments || manage_comments
      raise ArgumentError, 'comment writes require a selected work item' unless @item_id
    end

    if create_comments || manage_comments || @merge_request_id
      Note.singleton_class.prepend(NotePersistence)
    end
    if create_comments
      @comment = writer('forge_create_work_item_comment')
      @internal_comment = writer('forge_create_internal_work_item_comment')
      Mutations::Notes::Create::Note.prepend(CommentMutation)
    end
    if manage_comments
      @comment_update = writer('forge_update_work_item_comment')
      @comment_delete = writer('forge_delete_work_item_comment')
      Mutations::Notes::Update::Note.prepend(CommentUpdateMutation)
      Mutations::Notes::Destroy.prepend(CommentDeleteMutation)
    end
    if @merge_request_id
      @merge_request_comment = writer('forge_create_merge_request_comment')
      Projects::NotesController.prepend(MergeRequestComment)
    end
    @merge_request_diff_comment = create_merge_request_diff_comments ? writer('forge_create_merge_request_diff_comment') : nil
    if manage_merge_request_comments
      @merge_request_comment_update = writer('forge_update_merge_request_comment')
      @merge_request_comment_delete = writer('forge_delete_merge_request_comment')
    end
    @merge_request_diff_comment_update = manage_merge_request_diff_comments ? writer('forge_update_merge_request_diff_comment') : nil
    @merge_request_diff_comment_delete = manage_merge_request_diff_comments ? writer('forge_delete_merge_request_diff_comment') : nil
    if manage_merge_request_comments || manage_merge_request_diff_comments
      Projects::NotesController.prepend(MergeRequestCommentManagement)
    end
    if resolve_merge_request_discussions
      @discussion_resolution = writer('forge_update_merge_request_discussion')
      Discussion.prepend(DiscussionResolution)
      Projects::DiscussionsController.prepend(MergeRequestDiscussionResolution)
    end
    if manage_merge_request_drafts
      @draft_create = writer('forge_create_merge_request_draft')
      @draft_update = writer('forge_update_merge_request_draft')
      @draft_delete = writer('forge_delete_merge_request_draft')
      @draft_publish = writer('forge_publish_merge_request_draft_note')
      DraftNote.singleton_class.prepend(DraftPersistence)
      Projects::MergeRequests::DraftsController.prepend(MergeRequestDrafts)
      DraftNotes::PublishService.prepend(DraftPublication)
    end
    if manage_merge_request_metadata
      @merge_request_metadata = writer('forge_update_merge_request_metadata')
      MergeRequest.singleton_class.prepend(MergeRequestMetadataPersistence)
      Projects::MergeRequestsController.prepend(MergeRequestMetadata)
      Mutations::MergeRequests::SetLocked.prepend(MergeRequestMetadataMutation)
      Mutations::MergeRequests::SetMilestone.prepend(MergeRequestMetadataMutation)
      target = MergeRequest.find_by!(id: @merge_request_id, target_project_id: @project_id)
      @subscription_project_path = target.target_project.full_path
      @subscription_iid = target.iid.to_s
      @merge_request_subscription_insert = writer('forge_create_merge_request_subscription')
      @merge_request_subscription_update = writer('forge_update_merge_request_subscription')
      Subscription.singleton_class.prepend(MergeRequestSubscriptionPersistence)
      Mutations::MergeRequests::SetSubscription.prepend(MergeRequestSubscriptionMutation)
      @merge_request_assignee_insert = writer('forge_create_merge_request_assignee')
      @merge_request_assignee_delete = writer('forge_delete_merge_request_assignee')
      MergeRequestAssignee.singleton_class.prepend(MergeRequestAssigneePersistence)
      MergeRequestAssignee.relation_delegate_class(ActiveRecord::AssociationRelation).prepend(MergeRequestAssigneeRelation)
      Mutations::MergeRequests::SetAssignees.prepend(MergeRequestAssigneeMutation)
      @merge_request_reviewer_insert = writer('forge_create_merge_request_reviewer')
      @merge_request_reviewer_delete = writer('forge_delete_merge_request_reviewer')
      MergeRequestReviewer.singleton_class.prepend(MergeRequestReviewerPersistence)
      MergeRequestReviewer.relation_delegate_class(ActiveRecord::AssociationRelation).prepend(MergeRequestReviewerRelation)
      Mutations::MergeRequests::SetReviewers.prepend(MergeRequestReviewerMutation)
      @merge_request_label_namespace_id = target.target_project.project_namespace_id
      @merge_request_label_insert = writer('forge_create_merge_request_label_link')
      @merge_request_label_delete = writer('forge_delete_merge_request_label_link')
      LabelLink.singleton_class.prepend(MergeRequestLabelLinkPersistence)
      LabelLink.relation_delegate_class(ActiveRecord::AssociationRelation).prepend(MergeRequestLabelLinkRelation)
      Mutations::MergeRequests::SetLabels.prepend(MergeRequestLabelMutation)
    end
    if create_merge_requests
      @merge_request_target_project_id = Integer(merge_request_target_project_id || @project_id)
      if @merge_request_target_project_id != @project_id &&
          Project.find(@project_id).fork_network_member&.forked_from_project_id != @merge_request_target_project_id
        raise ArgumentError, 'the selected merge request source must be a direct fork of the target'
      end
      @merge_request_create = writer('forge_create_merge_request')
      MergeRequest.singleton_class.prepend(MergeRequestCreationPersistence)
      Projects::MergeRequests::CreationsController.prepend(MergeRequestCreation)
    end
    if manage_merge_request_state
      @merge_request_state = writer('forge_update_merge_request_state')
      MergeRequest.singleton_class.prepend(MergeRequestStatePersistence)
      MergeRequests::CloseService.prepend(MergeRequestClose)
      MergeRequests::ReopenService.prepend(MergeRequestReopen)
    end
    Mutations::WorkItems::Update.prepend(Mutation) if @item_id
    WorkItem.singleton_class.prepend(DatabaseUpdate)
  end

  def self.writer(symbol)
    Fiddle::Function.new(@library[symbol], [Fiddle::TYPE_INT, Fiddle::TYPE_VOIDP],
      Fiddle::TYPE_INT, need_gvl: true)
  end

  def self.actor_selected?(actor)
    actor&.id == @actor_id && actor.active?
  end

  def self.merge_request_creation_selected?(project, actor)
    project.id == @project_id && actor_selected?(actor)
  end

  def self.selected?(id, actor)
    actor_selected?(actor) && id.model_id.to_s == @item_id.to_s
  end

  def self.merge_request_selected?(project, merge_request, actor)
    project.id == @project_id && actor_selected?(actor) && merge_request.is_a?(MergeRequest) &&
      merge_request.id == @merge_request_id && merge_request.target_project_id == @project_id
  end

  def self.note_selected?(note)
    [Note, DiscussionNote].include?(note.class) && selected_note_owner?(note, allow_internal: true) &&
      note.noteable_type == 'Issue' && note.noteable_id == @item_id
  end

  def self.merge_request_note_selected?(note)
    return false unless note.noteable_type == 'MergeRequest' && note.noteable_id == @merge_request_id && note.commit_id.nil?

    if note.instance_of?(DiffNote)
      @merge_request_diff_comment_update && selected_note_owner?(note) &&
        diff_comment_position?(note.position, note.original_position, note.line_code)
    else
      @merge_request_comment_update && ordinary_note?(note)
    end
  end

  def self.ordinary_note?(note)
    [Note, DiscussionNote].include?(note.class) && selected_note_owner?(note)
  end

  def self.draft_selected?(draft)
    draft.instance_of?(DraftNote) && draft.project_id == @project_id &&
      draft.merge_request_id == @merge_request_id && draft.author_id == @actor_id &&
      [nil, 'Note', 'DiscussionNote'].include?(draft.note_type) &&
      !draft.internal? && !draft.resolve_discussion? &&
      DRAFT_POSITION_COLUMNS.all? { |name| draft.read_attribute_before_type_cast(name).nil? }
  end

  def self.selected_note_owner?(note, allow_internal: false)
    return false unless note.project_id == @project_id && note.author_id == @actor_id && !note.system?

    return note.internal? == note.confidential? if allow_internal

    !note.internal? && !note.confidential?
  end

  def self.diff_comment_position?(position, original, line_code)
    positions = [position, original]
    return false unless positions.all? { |entry| entry.is_a?(Gitlab::Diff::Position) && entry.complete? }

    line_code.nil? ? positions.all?(&:on_file?) : line_code.present? && positions.all?(&:on_text?)
  end

  def self.discussion_selected?(discussion, actor)
    return false unless actor_selected?(actor) &&
      (discussion.instance_of?(Discussion) || discussion.instance_of?(DiffDiscussion))
    return false unless discussion.noteable_type == 'MergeRequest' && discussion.noteable_id == @merge_request_id
    return false unless discussion.project_id == @project_id && discussion.noteable.target_project_id == @project_id

    diff = discussion.instance_of?(DiffDiscussion)
    note_class = diff ? DiffNote : DiscussionNote
    notes = discussion.notes
    return false unless notes.first.instance_of?(note_class)

    file = diff && notes.first.position&.on_file?
    notes.all? do |note|
      next false unless note.instance_of?(note_class)
      if file
        next false unless note.position&.on_file? && diff_comment_position?(note.position, note.original_position, note.line_code)
      elsif diff
        next false unless note.on_text?
      end

      note.project_id == @project_id &&
        note.noteable_type == 'MergeRequest' && note.noteable_id == @merge_request_id &&
        note.discussion_id == discussion.id && note.commit_id.nil? &&
        !note.system? && !note.internal? && !note.confidential?
    end
  end

  def self.with_scope(operation = :update, note: nil, discussion: nil, merge_request: nil)
    previous = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
    scope = Scope.new(operation, 0, nil, note, discussion, merge_request)
    ActiveSupport::IsolatedExecutionState[SCOPE_KEY] = scope
    yield scope
  ensure
    ActiveSupport::IsolatedExecutionState[SCOPE_KEY] = previous
  end

  def self.observe_state(observer)
    previous = ActiveSupport::IsolatedExecutionState[OBSERVER_KEY]
    ActiveSupport::IsolatedExecutionState[OBSERVER_KEY] = observer
    yield
  ensure
    ActiveSupport::IsolatedExecutionState[OBSERVER_KEY] = previous
  end

  def self.with_merge_request_state(action, project, merge_request, actor)
    return yield unless merge_request_selected?(project, merge_request, actor)

    with_scope(action, merge_request: merge_request) do |scope|
      result = yield
      ActiveSupport::IsolatedExecutionState[OBSERVER_KEY]&.call(action) if scope.writes == 1
      result
    end
  end

  def self.update_record(scope, connection, model, values, constraints)
    text = values.key?('title') || values.key?('description')
    flags = values.slice(*BOOLEAN_UPDATE_COLUMNS)
    return if flags.values.any? { |flag| ![true, false].include?(flag.value) }
    return unless text || values.key?('state_id') || flags.any?
    return unless constraints['id'] == @item_id && (values.keys - COLUMNS).empty?
    return unless values.key?('lock_version') == text
    return unless constraints.keys.sort == (text ? %w[id lock_version] : %w[id])
    return unless connection.transaction_open?

    mask, binds = bind_columns(COLUMNS, values)
    conditions = constraints.merge('project_id' => @project_id)
    keys = text ? %w[id project_id lock_version] : %w[id project_id]
    keys.each do |column|
      binds << ActiveRecord::Relation::QueryAttribute.new(column, conditions.fetch(column),
        model.type_for_attribute(column))
    end

    changed = execute(@update, mask) { |sql| connection.exec_update(sql, "#{model} Update", binds) }
    raise 'invalid scoped Rust work item update' unless [0, 1].include?(changed)
    raise ActiveRecord::RecordNotFound, 'work item is outside the configured project' if !text && changed.zero?

    scope.writes += changed
    changed
  end

  def self.insert_record(scope, connection, values, returning)
    return unless @create && returning == ['id'] && connection.transaction_open?
    return unless (values.keys - CREATE_COLUMNS).empty? && (CREATE_REQUIRED - values.keys).empty?
    return unless values['project_id'].value == @project_id && values['author_id'].value == @actor_id &&
      values['work_item_type_id'].value == @issue_type_id

    run_insert(scope, connection, values, CREATE_COLUMNS, @create, 'WorkItem Create')
  end

  def self.insert_merge_request(scope, connection, values, returning)
    return unless scope.writes.zero? && returning == ['id'] && connection.transaction_open?
    return unless (values.keys - MERGE_REQUEST_CREATE_COLUMNS).empty? &&
      (MERGE_REQUEST_CREATE_REQUIRED - values.keys).empty?
    return unless values['source_project_id'].value == @project_id &&
      values['target_project_id'].value == @merge_request_target_project_id && values['author_id'].value == @actor_id

    run_insert(scope, connection, values, MERGE_REQUEST_CREATE_COLUMNS, @merge_request_create, 'MergeRequest Create')
  end

  def self.update_merge_request_metadata(scope, connection, values, constraints)
    text = values.key?('title') || values.key?('description')
    locked = values.key?('discussion_locked')
    return if locked && ![true, false].include?(values.fetch('discussion_locked').value)
    milestone = values.key?('milestone_id')
    if milestone
      milestone_id = values.fetch('milestone_id').value
      return unless milestone_id.nil? || (milestone_id.is_a?(Integer) && milestone_id.positive?)
    end
    return unless text || locked || milestone
    return unless values.key?('lock_version') == text && (values.keys - MERGE_REQUEST_METADATA_COLUMNS).empty?
    return unless constraints.keys.sort == (text ? %w[id lock_version] : %w[id]) &&
      constraints['id'] == @merge_request_id
    return unless connection.transaction_open?
    if values.key?('draft')
      return unless values.key?('title') && values.fetch('draft').value == MergeRequest.draft?(values.fetch('title').value)
    end

    mask, binds = bind_columns(MERGE_REQUEST_METADATA_COLUMNS, values)
    conditions = constraints.merge('target_project_id' => @project_id)
    keys = text ? %w[id target_project_id lock_version] : %w[id target_project_id]
    keys.each do |column|
      binds << ActiveRecord::Relation::QueryAttribute.new(column, conditions.fetch(column),
        MergeRequest.type_for_attribute(column))
    end
    changed = execute(@merge_request_metadata, mask) do |sql|
      connection.exec_update(sql, 'Rust MergeRequest Metadata', binds)
    end
    raise 'invalid scoped Rust merge request update' unless [0, 1].include?(changed)
    raise ActiveRecord::RecordNotFound, 'merge request is outside the configured project' if !text && changed.zero?

    scope.writes += changed
    changed
  end

  def self.merge_request_subscription_keys
    { 'user_id' => @actor_id, 'subscribable_id' => @merge_request_id,
      'subscribable_type' => 'MergeRequest', 'project_id' => @project_id }
  end

  def self.merge_request_subscription_selected?(project_path, iid)
    project_path.casecmp?(@subscription_project_path) && iid == @subscription_iid
  end

  def self.insert_merge_request_subscription(scope, connection, values, returning)
    return unless returning == ['id'] && connection.transaction_open?
    return unless (values.keys - MERGE_REQUEST_SUBSCRIPTION_INSERT).empty?
    return unless merge_request_subscription_keys.all? { |name, expected| values[name]&.value == expected }
    return unless [true, false].include?(values['subscribed']&.value)

    run_insert(scope, connection, values, MERGE_REQUEST_SUBSCRIPTION_INSERT,
      @merge_request_subscription_insert, 'MergeRequest Subscription Create')
  end

  def self.update_merge_request_subscription(scope, connection, values, constraints)
    return unless connection.transaction_open? && constraints.keys == ['id']
    return unless (values.keys - MERGE_REQUEST_SUBSCRIPTION_UPDATE).empty?
    return unless [true, false].include?(values['subscribed']&.value)

    mask, binds = bind_columns(MERGE_REQUEST_SUBSCRIPTION_UPDATE, values)
    constraints.merge(merge_request_subscription_keys).each do |column, value|
      binds << ActiveRecord::Relation::QueryAttribute.new(column, value, Subscription.type_for_attribute(column))
    end
    changed = execute(@merge_request_subscription_update, mask) do |sql|
      connection.exec_update(sql, 'Rust MergeRequest Subscription Update', binds)
    end
    raise ActiveRecord::RecordNotFound, 'subscription is outside the configured merge request' if changed.zero?
    raise 'invalid scoped Rust merge request subscription update' unless changed == 1

    scope.writes += changed
    changed
  end

  def self.merge_request_participant_values(connection, values, returning, model, columns)
    return unless returning == ['id'] && connection.transaction_open?
    return unless (values.keys - columns).empty?
    return unless values['merge_request_id']&.value == @merge_request_id

    user_id = values['user_id']&.value
    project_id = values['project_id']&.value
    return unless user_id.is_a?(Integer) && user_id.positive?
    return unless project_id.nil? || project_id == @project_id

    # CE fills a missing project_id from the merge request's target project in a database trigger.
    project = ActiveRecord::Relation::QueryAttribute.new('project_id', @project_id,
      model.type_for_attribute('project_id'))
    values.merge('project_id' => project)
  end

  def self.insert_merge_request_assignee(scope, connection, values, returning)
    values = merge_request_participant_values(connection, values, returning,
      MergeRequestAssignee, MERGE_REQUEST_ASSIGNEE_INSERT)
    return unless values

    run_insert(scope, connection, values, MERGE_REQUEST_ASSIGNEE_INSERT,
      @merge_request_assignee_insert, 'MergeRequest Assignee Create')
  end

  def self.insert_merge_request_reviewer(scope, connection, values, returning)
    state = values['state']
    return if state && state.value_for_database != MergeRequestReviewer.states.fetch('unreviewed')

    values = merge_request_participant_values(connection, values.except('state'), returning,
      MergeRequestReviewer, MERGE_REQUEST_REVIEWER_INSERT)
    return unless values

    run_insert(scope, connection, values, MERGE_REQUEST_REVIEWER_INSERT,
      @merge_request_reviewer_insert, 'MergeRequest Reviewer Create')
  end

  def self.merge_request_link_keys(relation, reflection, foreign_key, keys, multiple: false)
    association = relation.proxy_association
    owner = association.owner
    return unless association.reflection.name == reflection && owner.is_a?(MergeRequest)
    return unless owner.id == @merge_request_id && owner.target_project_id == @project_id
    return unless relation.values.except(:where, :extending).empty? && relation.extending_values.empty?

    model = relation.model
    actual = relation.where_clause
    id = actual.to_h(model.table_name, equality_only: true)[foreign_key]
    if multiple && id.nil? && actual.ast.is_a?(Arel::Nodes::And)
      membership = actual.ast.children.find do |predicate|
        predicate.is_a?(Arel::Nodes::HomogeneousIn) && predicate.type == :in &&
          predicate.attribute == model.arel_table[foreign_key]
      end
      id = membership&.values
    end
    ids = Array.wrap(id)
    return unless multiple || id.is_a?(Integer)
    return unless ids.any? && ids.all? { |value| value.is_a?(Integer) && value.positive? }

    keys = keys.merge(foreign_key => id)
    expected = model.unscoped.where(keys).where_clause
    # ActiveRecord can repeat the polymorphic constraint. Only identical equalities are interchangeable.
    keys if (actual - expected).empty? && (expected - actual).empty?
  end

  def self.delete_merge_request_link(relation, keys, writer, label, mode: 0)
    model = relation.model
    model.with_connection do |connection|
      return unless connection.transaction_open?

      binds = keys.map do |column, value|
        type = model.type_for_attribute(column)
        type = ActiveRecord::ConnectionAdapters::PostgreSQL::OID::Array.new(type) if value.is_a?(Array)
        ActiveRecord::Relation::QueryAttribute.new(column, value, type)
      end
      changed = execute(writer, mode) { |sql| connection.delete(sql, label, binds) }
      relation.reset
      changed
    end
  end

  def self.delete_merge_request_participant(scope, relation, reflection, writer, label)
    keys = merge_request_link_keys(relation, reflection, 'user_id', { 'merge_request_id' => @merge_request_id })
    return unless keys

    changed = delete_merge_request_link(relation, keys.merge('project_id' => @project_id), writer, label)
    if changed
      raise 'invalid scoped Rust merge request participant deletion' unless changed.between?(0, 1)

      scope.deleted_link_ids = [keys['user_id']] if changed == 1
    end
    changed
  end

  def self.delete_merge_request_assignee(scope, relation)
    delete_merge_request_participant(scope, relation, :merge_request_assignees,
      @merge_request_assignee_delete, 'MergeRequest Assignee Remove')
  end

  def self.delete_merge_request_reviewer(scope, relation)
    changed = delete_merge_request_participant(scope, relation, :merge_request_reviewers,
      @merge_request_reviewer_delete, 'MergeRequest Reviewer Remove')
    changed if changed&.positive?
  end

  def self.insert_merge_request_label(scope, connection, values, returning)
    return unless returning == ['id'] && connection.transaction_open?
    return unless (values.keys - MERGE_REQUEST_LABEL_INSERT).empty?
    return unless values['target_type']&.value == 'MergeRequest' && values['target_id']&.value == @merge_request_id
    return unless values['namespace_id']&.value == @merge_request_label_namespace_id

    label_id = values['label_id']&.value
    return unless label_id.is_a?(Integer) && label_id.positive?
    return unless merge_request_label_supported?(label_id)

    run_insert(scope, connection, values, MERGE_REQUEST_LABEL_INSERT, @merge_request_label_insert,
      'MergeRequest Label Link Create')
  end

  def self.delete_merge_request_label(scope, relation)
    keys = merge_request_link_keys(relation, :label_links, 'label_id',
      { 'target_id' => @merge_request_id, 'target_type' => 'MergeRequest' }, multiple: true)
    return unless keys

    label_ids = keys['label_id']
    bulk = label_ids.is_a?(Array)
    return unless bulk || merge_request_label_supported?(label_ids)
    return if relation.where.not(namespace_id: @merge_request_label_namespace_id).exists?

    keys['namespace_id'] = @merge_request_label_namespace_id
    binds = MERGE_REQUEST_LABEL_KEYS.index_with { |column| keys.fetch(column) }
    changed = delete_merge_request_link(relation, binds, @merge_request_label_delete, 'MergeRequest Label Link Remove',
      mode: bulk ? 1 : 0)
    return if changed.nil? || changed.zero?

    raise 'invalid scoped Rust merge request label deletion' if changed.negative?

    scope.deleted_link_ids = Array.wrap(label_ids)
    changed
  end

  def self.merge_request_label_supported?(label_id)
    return true if ProjectLabel.exists?(id: label_id, project_id: @project_id)

    namespace = Project.where(id: @project_id).select(:namespace_id)
    group_id, ancestry = Group.where(id: namespace).pick(:id, :traversal_ids)
    group_id && GroupLabel.exists?(id: label_id, group_id: [group_id, *ancestry])
  end

  def self.with_merge_request_mutation(request, actor, operation)
    return yield unless request && actor_selected?(actor)

    with_scope(operation) do |scope|
      result = yield
      if (scope.writes == 1 || scope.deleted_link_ids) && result[:merge_request] && result[:errors].empty?
        request.env["forge.ce_#{operation}"] = 'rust' if scope.writes == 1
        request.env["forge.ce_#{operation}_delete"] = 'rust' if scope.deleted_link_ids
      end
      result
    end
  end

  def self.update_merge_request_state(scope, connection, values, constraints)
    return unless constraints == { 'id' => @merge_request_id } && connection.transaction_open?
    from, to, cleared = scope.operation == :close ? [:opened, :closed, 'merge_error'] : [:closed, :opened, 'merge_jid']
    states = MergeRequest.available_states
    return unless values['state_id']&.value == states.fetch(to)
    return unless (values.keys - ['state_id', 'updated_at', cleared]).empty? && values[cleared]&.value.nil?

    mask, binds = bind_columns(MERGE_REQUEST_STATE_COLUMNS, values)
    predicates = { 'id' => @merge_request_id, 'target_project_id' => @project_id, 'state_id' => states.fetch(from) }
    predicates.each do |column, value|
      binds << ActiveRecord::Relation::QueryAttribute.new(column, value, MergeRequest.type_for_attribute(column))
    end
    changed = execute(@merge_request_state, mask) do |sql|
      connection.exec_update(sql, 'Rust MergeRequest State', binds)
    end
    raise ActiveRecord::StaleObjectError.new(scope.merge_request, 'update') if changed.zero?
    raise 'invalid scoped Rust merge request state update' unless changed == 1

    scope.writes += changed
    changed
  end

  def self.insert_comment(scope, connection, values, returning)
    type = values['type']&.value
    diff = type == 'DiffNote'
    if scope.operation == :merge_request_comment
      writer = diff ? @merge_request_diff_comment : @merge_request_comment
      target, noteable_type = [@merge_request_id, 'MergeRequest']
    else
      writer, target, noteable_type = [@comment, @item_id, 'Issue']
    end
    return unless writer && returning == ['id'] && connection.transaction_open?
    columns, required = diff ? [DIFF_COMMENT_COLUMNS, DIFF_COMMENT_REQUIRED] : [COMMENT_COLUMNS, COMMENT_REQUIRED]
    return unless (values.keys - columns).empty? && (required - values.keys).empty?
    return unless values['project_id'].value == @project_id && values['author_id'].value == @actor_id &&
      values['noteable_id'].value == target && values['noteable_type'].value == noteable_type
    if diff
      return unless scope.operation == :merge_request_comment
      position, original = %w[position original_position].map { |column| values.fetch(column).value }
      return unless diff_comment_position?(position, original, values['line_code']&.value)

      values = values.except('line_code') if position.on_file?
    else
      return unless [nil, 'DiscussionNote'].include?(type)
    end
    return if %w[system namespace_id organization_id].any? { |column| values[column]&.value }

    confidential = values['confidential']&.value
    internal = values['internal']&.value
    if confidential || internal
      return unless scope.operation == :comment && confidential == true && internal == true

      writer = @internal_comment
    end

    run_insert(scope, connection, values, columns, writer, 'Note Create')
  end

  def self.insert_draft(scope, connection, values, returning)
    return unless returning == ['id'] && connection.transaction_open?
    return unless (values.keys - DRAFT_COLUMNS).empty? && (DRAFT_REQUIRED - values.keys).empty?
    return unless values['project_id'].value == @project_id && values['author_id'].value == @actor_id &&
      values['merge_request_id'].value == @merge_request_id
    return unless [nil, 'Note', 'DiscussionNote'].include?(values['note_type']&.value)
    return if values['internal']&.value || values['resolve_discussion']&.value

    run_insert(scope, connection, values, DRAFT_COLUMNS, @draft_create, 'DraftNote Create')
  end

  def self.change_draft(scope, connection, constraints, values = nil)
    return unless connection.transaction_open? && constraints == { 'id' => scope.note.id }
    return unless !values || values.keys == ['note']

    writer, adapter, label = values ? [@draft_update, :exec_update, 'DraftNote Update'] :
      [@draft_delete, :exec_delete, 'DraftNote Destroy']
    mask, binds = values ? bind_columns(%w[note], values) : [0, []]
    ids = [scope.note.id, @project_id, @merge_request_id, @actor_id]
    DRAFT_SCOPE_COLUMNS.zip(ids).each do |name, id|
      binds << ActiveRecord::Relation::QueryAttribute.new(name, id, DraftNote.type_for_attribute(name))
    end
    changed = execute(writer, mask) { |sql| connection.public_send(adapter, sql, label, binds) }
    raise 'invalid scoped Rust draft count' unless [0, 1].include?(changed)

    scope.writes += changed
    changed
  end

  def self.insert_published_draft(scope, connection, values, returning)
    return unless returning == ['id'] && connection.transaction_open?
    return unless (values.keys - REVIEW_NOTE_COLUMNS).empty? && (COMMENT_REQUIRED - values.keys).empty?
    return unless values['project_id'].value == @project_id && values['author_id'].value == @actor_id &&
      values['noteable_id'].value == @merge_request_id && values['noteable_type'].value == 'MergeRequest'
    return unless [nil, 'DiscussionNote'].include?(values['type']&.value)
    return if %w[confidential internal system namespace_id organization_id].any? { |name| values[name]&.value }
    return unless values['review_id']&.value == scope.note.review&.id

    values = values.except('review_id') unless scope.note.review
    run_insert(scope, connection, values, REVIEW_NOTE_COLUMNS, @draft_publish, 'Publish DraftNote')
  end

  def self.update_comment(scope, connection, model, values)
    writer = if scope.operation == :merge_request_comment_update
               model == DiffNote ? @merge_request_diff_comment_update : @merge_request_comment_update
             else
               @comment_update
             end
    return unless writer && values.key?('note') && (values.keys - COMMENT_UPDATE_COLUMNS).empty?
    return if values.key?('updated_by_id') && values['updated_by_id'].value != @actor_id

    mask, binds = bind_columns(COMMENT_UPDATE_COLUMNS, values)
    mutate_comment(scope, connection, model, writer, mask, binds, 'Note Update', :update)
  end

  def self.delete_comment(scope, connection, model)
    writer = if scope.operation == :merge_request_comment_delete
               model == DiffNote ? @merge_request_diff_comment_delete : @merge_request_comment_delete
             else
               @comment_delete
             end
    return unless writer

    mutate_comment(scope, connection, model, writer, 0, [], 'Note Destroy', :delete)
  end

  def self.mutate_comment(scope, connection, model, operation, mask, binds, label, adapter)
    return unless connection.transaction_open?

    target = scope.note.noteable_type == 'MergeRequest' ? @merge_request_id : @item_id
    values = [scope.note.id, @project_id, target, @actor_id]
    COMMENT_SCOPE_COLUMNS.zip(values).each do |column, value|
      binds << ActiveRecord::Relation::QueryAttribute.new(column, value, model.type_for_attribute(column))
    end
    mask |= FILE_DIFF_COMMENT if model == DiffNote && scope.note.position.on_file?
    mask |= INTERNAL_ISSUE_COMMENT if scope.note.noteable_type == 'Issue' && scope.note.internal?
    changed = execute(operation, mask) { |sql| connection.public_send(adapter, sql, label, binds) }
    raise 'invalid scoped Rust note row count' unless [0, 1].include?(changed)

    scope.writes += changed
    changed
  end

  def self.update_discussion(scope, discussion, resolver: nil)
    notes = discussion.notes
    ids = notes.map(&:id).uniq
    binds = %w[updated_at project_id noteable_id discussion_id].zip(
      [Time.current, @project_id, @merge_request_id, discussion.id]
    ).map do |column, value|
      ActiveRecord::Relation::QueryAttribute.new(column, value, Note.type_for_attribute(column))
    end
    id_array = ActiveRecord::ConnectionAdapters::PostgreSQL::OID::Array.new(Note.type_for_attribute('id'))
    binds << ActiveRecord::Relation::QueryAttribute.new('ids', ids, id_array)
    if resolver
      binds << ActiveRecord::Relation::QueryAttribute.new('resolved_by_id', resolver.id,
        Note.type_for_attribute('resolved_by_id'))
    end
    mode = resolver ? RESOLVE_DISCUSSION : 0
    if discussion.instance_of?(DiffDiscussion)
      mode |= DIFF_DISCUSSION
      mode |= FILE_DISCUSSION if notes.first.position&.on_file?
    end
    changed = Note.with_connection do |connection|
      execute(@discussion_resolution, mode) do |sql|
        # The controller already read this thread. Invalidate the Rails query cache like update_all.
        connection.update(sql, 'Merge request discussion resolution', binds)
      end
    end
    raise 'invalid scoped Rust discussion row count' unless changed.between?(0, ids.length)

    scope.writes += changed
  end

  def self.run_insert(scope, connection, values, allowed, operation, label)
    mask, binds = bind_columns(allowed, values)
    row = nil
    changed = execute(operation, mask) do |sql|
      rows = connection.exec_query(sql, label, binds).rows
      row = rows.first
      rows.length
    end
    raise 'invalid scoped Rust work item insert' unless changed == 1 && row&.length == 1 && row.first

    scope.writes += changed
    scope.inserted_id = row.first
    row
  end

  def self.bind_columns(columns, values)
    mask = 0
    binds = columns.filter_map.with_index do |column, bit|
      next unless values.key?(column)

      mask |= 1 << bit
      values.fetch(column)
    end
    [mask, binds]
  end

  def self.execute(function, mask)
    failure = nil
    writer = Fiddle::Closure::BlockCaller.new(Fiddle::TYPE_INT, [Fiddle::TYPE_VOIDP, Fiddle::TYPE_SIZE_T]) do |sql, length|
      yield(sql.to_s(length))
    rescue StandardError => error
      failure = error
      -1
    end

    changed = function.call(mask, writer)
    raise failure if failure
    changed
  end

  module CreateMutation
    def resolve(project_path: nil, namespace_path: nil, **attributes)
      request = context[:request]
      return super unless request && ForgeCeWorkItems.actor_selected?(current_user)

      ForgeCeWorkItems.with_scope(:create) do |scope|
        result = super
        if scope.writes == 1 && result[:work_item] && result[:errors].empty?
          request.env['forge.ce_work_item_create'] = 'rust'
        end
        result
      end
    end
  end

  module Mutation
    def resolve(id:, **attributes)
      request = context[:request]
      lock = attributes[:notes_widget]&.to_h&.fetch(:discussion_locked, nil)
      supported = attributes.key?(:title) || attributes[:description_widget]&.to_h&.key?(:description) ||
        %w[close reopen].include?(attributes[:state_event]) ||
        [true, false].include?(attributes[:confidential]) || [true, false].include?(lock)
      return super unless request && supported && ForgeCeWorkItems.selected?(id, current_user)

      ForgeCeWorkItems.with_scope do |scope|
        result = super
        if scope.writes == 1 && result[:work_item] && result[:errors].empty?
          request.env['forge.ce_work_item_write'] = 'rust'
        end
        result
      end
    end
  end

  module CommentMutation
    def resolve(args)
      request = context[:request]
      id = args[:noteable_id]
      return super unless request && %w[WorkItem Issue].include?(id&.model_name) &&
        ForgeCeWorkItems.selected?(id, current_user)

      ForgeCeWorkItems.with_scope(:comment) do |scope|
        result = super
        if scope.writes == 1 && result[:note]&.id == scope.inserted_id && result[:errors].empty?
          request.env['forge.ce_work_item_comment'] = 'rust'
        end
        result
      end
    end
  end

  module MergeRequestComment
    def create
      return super unless ForgeCeWorkItems.merge_request_selected?(project, noteable, current_user)

      ForgeCeWorkItems.with_scope(:merge_request_comment) do |scope|
        result = super
        if scope.writes == 1 && @note&.id == scope.inserted_id && response.successful?
          request.env['forge.ce_merge_request_comment'] = 'rust'
          request.env['forge.ce_merge_request_diff_comment'] = 'rust' if @note.instance_of?(DiffNote)
        end
        result
      end
    end
  end

  module MergeRequestCommentManagement
    def update
      with_merge_request_comment(:merge_request_comment_update) { super }
    end

    def destroy
      with_merge_request_comment(:merge_request_comment_delete) { super }
    end

    private

    def with_merge_request_comment(operation)
      return yield unless ForgeCeWorkItems.actor_selected?(current_user) &&
        ForgeCeWorkItems.merge_request_note_selected?(note)

      ForgeCeWorkItems.with_scope(operation, note: note) do |scope|
        result = yield
        if scope.writes == 1 && response.successful?
          request.env["forge.ce_#{operation}"] = 'rust'
        end
        result
      end
    end
  end

  module MergeRequestDiscussionResolution
    def resolve
      with_resolution(:merge_request_discussion_resolve) { super }
    end

    def unresolve
      with_resolution(:merge_request_discussion_reopen) { super }
    end

    private

    def with_resolution(operation)
      return yield unless ForgeCeWorkItems.discussion_selected?(discussion, current_user)

      ForgeCeWorkItems.with_scope(operation, discussion: discussion) do |scope|
        result = yield
        request.env['forge.ce_merge_request_discussion'] = 'rust' if scope.writes.positive? && response.successful?
        result
      end
    end
  end

  module DiscussionResolution
    def resolve!(current_user)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_discussion_resolve &&
        scope.discussion.equal?(self) && ForgeCeWorkItems.actor_selected?(current_user)
      return unless resolvable?

      update { ForgeCeWorkItems.update_discussion(scope, self, resolver: current_user) }
    end

    def unresolve!
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_discussion_reopen && scope.discussion.equal?(self)
      return unless resolvable?

      update { ForgeCeWorkItems.update_discussion(scope, self) }
    end
  end

  module CommentTarget
    private

    def authorized_find!(...)
      found = super
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      if scope && %i[comment_update comment_delete].include?(scope.operation) && ForgeCeWorkItems.note_selected?(found)
        scope.note = found
      end
      found
    end
  end

  module CommentUpdateMutation
    include CommentTarget

    def resolve(args)
      request = context[:request]
      return super unless request && args[:body] && ForgeCeWorkItems.actor_selected?(current_user)

      ForgeCeWorkItems.with_scope(:comment_update) do |scope|
        result = super
        if scope.writes == 1 && result[:note]&.id == scope.note&.id && result[:errors].empty?
          request.env['forge.ce_work_item_comment_update'] = 'rust'
        end
        result
      end
    end
  end

  module CommentDeleteMutation
    include CommentTarget

    def resolve(id:)
      request = context[:request]
      return super unless request && ForgeCeWorkItems.actor_selected?(current_user)

      ForgeCeWorkItems.with_scope(:comment_delete) do |scope|
        result = super
        if scope.writes == 1 && scope.note&.destroyed? && result[:errors].empty?
          request.env['forge.ce_work_item_comment_delete'] = 'rust'
        end
        result
      end
    end
  end

  module NotePersistence
    def _insert_record(connection, values, returning)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      if scope&.operation == :merge_request_draft_note && !global_current_scope && [Note, DiscussionNote].include?(self)
        return ForgeCeWorkItems.insert_published_draft(scope, connection, values, returning) || super
      end
      return super unless %i[comment merge_request_comment].include?(scope&.operation) && !global_current_scope
      return super unless [Note, DiscussionNote].include?(self) ||
        (scope.operation == :merge_request_comment && self == DiffNote)

      ForgeCeWorkItems.insert_comment(scope, connection, values, returning) || super
    end

    def _update_record(values, constraints)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless %i[comment_update merge_request_comment_update].include?(scope&.operation) &&
        native_comment?(scope, constraints)

      with_connection do |connection|
        ForgeCeWorkItems.update_comment(scope, connection, self, values)
      end || super
    end

    def _delete_record(constraints)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless %i[comment_delete merge_request_comment_delete].include?(scope&.operation) &&
        native_comment?(scope, constraints)

      with_connection do |connection|
        ForgeCeWorkItems.delete_comment(scope, connection, self)
      end || super
    end

    private

    def native_comment?(scope, constraints)
      scope.note.instance_of?(self) && constraints == { 'id' => scope.note.id } &&
        !build_default_constraint && !global_current_scope
    end
  end

  module DraftPersistence
    def _insert_record(connection, values, returning)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :draft_create && !global_current_scope

      ForgeCeWorkItems.insert_draft(scope, connection, values, returning) || super
    end

    def _update_record(values, constraints)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :draft_update

      with_connection { |connection| ForgeCeWorkItems.change_draft(scope, connection, constraints, values) } || super
    end

    def _delete_record(constraints)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :draft_delete

      with_connection { |connection| ForgeCeWorkItems.change_draft(scope, connection, constraints) } || super
    end
  end

  module MergeRequestDrafts
    def create
      with_draft_write(:draft_create) { super }
    end

    def update
      with_draft_write(:draft_update, existing: true) { super }
    end

    def destroy
      with_draft_write(:draft_delete, existing: true) { super }
    end

    def publish
      with_draft_write(:draft_publish) { super }
    end

    private

    def with_draft_write(operation, existing: false)
      return yield unless ForgeCeWorkItems.merge_request_selected?(merge_request.target_project, merge_request, current_user)

      draft = draft_note if existing
      return yield if existing && !ForgeCeWorkItems.draft_selected?(draft)

      ForgeCeWorkItems.with_scope(operation, note: draft) do |scope|
        result = yield
        request.env["forge.ce_#{operation}"] = 'rust' if scope.writes.positive? && response.successful?
        result
      end
    end
  end

  module DraftPublication
    private

    def create_note_from_draft(draft, executing_user, ...)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :draft_publish && ForgeCeWorkItems.draft_selected?(draft) &&
        ForgeCeWorkItems.actor_selected?(executing_user)

      ForgeCeWorkItems.with_scope(:merge_request_draft_note, note: draft) do |entry|
        note = super
        scope.writes += entry.writes if note.id == entry.inserted_id && note.persisted?
        note
      end
    end
  end

  module MergeRequestCreation
    def create
      return super unless ForgeCeWorkItems.merge_request_creation_selected?(project, current_user)

      ForgeCeWorkItems.with_scope(:merge_request_create) do |scope|
        result = super
        if response.redirect? && @merge_request&.persisted? && scope.inserted_id == @merge_request.id
          request.env['forge.ce_merge_request_create'] = 'rust'
        end
        result
      end
    end
  end

  module MergeRequestCreationPersistence
    def _insert_record(connection, values, returning)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_create && self == MergeRequest && !global_current_scope

      ForgeCeWorkItems.insert_merge_request(scope, connection, values, returning) || super
    end
  end

  module MergeRequestMetadata
    def update
      return super unless ForgeCeWorkItems.merge_request_selected?(merge_request.target_project, merge_request, current_user)

      ForgeCeWorkItems.with_scope(:merge_request_metadata) do |scope|
        result = super
        request.env['forge.ce_merge_request_metadata'] = 'rust' if scope.writes.positive? && (200..399).cover?(response.status)
        result
      end
    end
  end

  module MergeRequestMetadataPersistence
    def _update_record(values, constraints)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_metadata && self == MergeRequest &&
        !build_default_constraint && !global_current_scope

      with_connection do |connection|
        ForgeCeWorkItems.update_merge_request_metadata(scope, connection, values, constraints)
      end || super
    end
  end

  module MergeRequestMetadataMutation
    def resolve(...)
      ForgeCeWorkItems.with_merge_request_mutation(context[:request], current_user, :merge_request_metadata) do
        super
      end
    end
  end

  module MergeRequestSubscriptionMutation
    def resolve(project_path:, iid:, subscribed_state:)
      return super unless ForgeCeWorkItems.merge_request_subscription_selected?(project_path, iid)

      ForgeCeWorkItems.with_merge_request_mutation(context[:request], current_user, :merge_request_subscription) do
        super
      end
    end
  end

  module MergeRequestSubscriptionPersistence
    def _insert_record(connection, values, returning)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_subscription && self == Subscription && !global_current_scope

      ForgeCeWorkItems.insert_merge_request_subscription(scope, connection, values, returning) || super
    end

    def _update_record(values, constraints)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_subscription && self == Subscription && !global_current_scope

      with_connection do |connection|
        ForgeCeWorkItems.update_merge_request_subscription(scope, connection, values, constraints)
      end || super
    end
  end

  module MergeRequestAssigneeMutation
    def resolve(...)
      ForgeCeWorkItems.with_merge_request_mutation(context[:request], current_user, :merge_request_assignee) do
        super
      end
    end
  end

  module MergeRequestAssigneePersistence
    def _insert_record(connection, values, returning)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_assignee && self == MergeRequestAssignee && !global_current_scope

      ForgeCeWorkItems.insert_merge_request_assignee(scope, connection, values, returning) || super
    end
  end

  module MergeRequestReviewerMutation
    def resolve(...)
      ForgeCeWorkItems.with_merge_request_mutation(context[:request], current_user, :merge_request_reviewer) do
        super
      end
    end
  end

  module MergeRequestReviewerPersistence
    def _insert_record(connection, values, returning)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_reviewer && self == MergeRequestReviewer && !global_current_scope

      ForgeCeWorkItems.insert_merge_request_reviewer(scope, connection, values, returning) || super
    end
  end

  module MergeRequestReviewerRelation
    def delete_all
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_reviewer && model == MergeRequestReviewer

      ForgeCeWorkItems.delete_merge_request_reviewer(scope, self) || super
    end
  end

  module MergeRequestAssigneeRelation
    def delete_all
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_assignee && model == MergeRequestAssignee

      ForgeCeWorkItems.delete_merge_request_assignee(scope, self) || super
    end
  end

  module MergeRequestLabelMutation
    def resolve(...)
      ForgeCeWorkItems.with_merge_request_mutation(context[:request], current_user, :merge_request_label) do
        super
      end
    end
  end

  module MergeRequestLabelLinkPersistence
    def _insert_record(connection, values, returning)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_label && self == LabelLink && !global_current_scope

      ForgeCeWorkItems.insert_merge_request_label(scope, connection, values, returning) || super
    end
  end

  module MergeRequestLabelLinkRelation
    def delete_all
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :merge_request_label && model == LabelLink

      ForgeCeWorkItems.delete_merge_request_label(scope, self) || super
    end
  end

  module MergeRequestClose
    def execute(merge_request, ...)
      return super if params[:skip_authorization].present?

      ForgeCeWorkItems.with_merge_request_state(:close, project, merge_request, current_user) { super }
    end
  end

  module MergeRequestReopen
    def execute(merge_request)
      ForgeCeWorkItems.with_merge_request_state(:reopen, project, merge_request, current_user) { super }
    end
  end

  module MergeRequestStatePersistence
    def _update_record(values, constraints)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless %i[close reopen].include?(scope&.operation) && self == MergeRequest &&
        !build_default_constraint && !global_current_scope

      with_connection do |connection|
        ForgeCeWorkItems.update_merge_request_state(scope, connection, values, constraints)
      end || super
    end
  end

  module DatabaseUpdate
    def _update_record(values, constraints)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :update && self == WorkItem && !build_default_constraint && !global_current_scope

      changed = with_connection do |connection|
        ForgeCeWorkItems.update_record(scope, connection, self, values, constraints)
      end
      changed.nil? ? super : changed
    end

    def _insert_record(connection, values, returning)
      scope = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless scope&.operation == :create && self == WorkItem && !global_current_scope

      ForgeCeWorkItems.insert_record(scope, connection, values, returning) || super
    end
  end
end
