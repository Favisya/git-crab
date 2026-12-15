# Run the original GitLab branch form and controller against stock and Rust Gitaly.
require 'open3'
require 'securerandom'
require 'warden/test/helpers'

project = Project.find_by_full_path(ENV.fetch('FORGE_TEST_PROJECT'))
raise 'expected the designated private project' unless project&.private? && project.id == Integer(ENV.fetch('FORGE_TEST_PROJECT_ID'))

owner = User.find_by!(username: ENV.fetch('FORGE_TEST_OWNER'))
actor = User.find_by!(username: ENV.fetch('FORGE_TEST_PEER'))
raise 'use a test owner and a non-member peer' unless Ability.allowed?(owner, :admin_project, project) && !Ability.allowed?(actor, :read_project, project)

Warden.test_mode!
nonce = "forge-branch-#{SecureRandom.hex(5)}"
paths = %w[stock rust].to_h { |side| [side, "#{nonce}-#{side}"] }
protected = paths.transform_values { |branch| "#{branch}-protected" }
race = "#{nonce}-race"
tag_names = %w[stock rust stock-protected rust-protected stock-delete-protected rust-delete-protected race].to_h do |case_name|
  [case_name, "#{nonce}-tag-#{case_name}"]
end
annotated_refs = {}
settings = Gitlab.config.repositories.storages[project.repository.raw_repository.storage]
original = settings.slice('gitaly_address', 'gitaly_token')
target = project.repository.commit(project.default_branch).id
repo_dir = ENV.fetch('FORGE_TEST_BARE_REPOSITORY')

def read_ref(repo_dir, name, namespace = 'heads')
  stdout, _, status = Open3.capture3('/opt/gitlab/embedded/bin/git', "--git-dir=#{repo_dir}", 'rev-parse',
    '--verify', "refs/#{namespace}/#{name}")
  stdout.strip if status.success?
end

def submit(project, actor, branch)
  session = ActionDispatch::Integration::Session.new(Rails.application)
  session.host!(Gitlab.host_with_port)
  session.https!(Gitlab.config.gitlab.https)
  base = "/#{project.full_path}/-/branches"
  Warden.on_next_request { |proxy| proxy.set_user(actor, scope: :user) }
  session.get("#{base}/new")
  return { code: session.response.status } unless session.response.status == 200

  form = Nokogiri::HTML(session.response.body).at_css('#new-branch-form')
  raise 'missing original GitLab branch form' unless form && form['action'] == base

  token = form.at_css('input[name=authenticity_token]')['value']
  started = Process.clock_gettime(Process::CLOCK_MONOTONIC)
  session.post(base, params: { branch_name: branch, ref: project.default_branch, authenticity_token: token },
    headers: { 'Origin' => "#{Gitlab.config.gitlab.https ? 'https' : 'http'}://#{Gitlab.host_with_port}" })
  elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - started
  body = Nokogiri::HTML(session.response.body)
  {
    code: session.response.status,
    sha: session.response.redirect? ? read_ref(ENV.fetch('FORGE_TEST_BARE_REPOSITORY'), branch) : nil,
    target: session.response.location && URI(session.response.location).path.sub(branch, '<branch>'),
    error: body.at_css('#branch_name_error')&.text&.strip&.gsub(branch, '<branch>'),
    ms: (elapsed * 1000).round(2)
  }
end

begin
  member = project.team.add_developer(actor, current_user: owner)
  rule = ProtectedBranches::CreateService.new(project, owner, name: "#{nonce}-*-protected",
    push_access_levels_attributes: [{ access_level: Gitlab::Access::MAINTAINER }],
    merge_access_levels_attributes: [{ access_level: Gitlab::Access::MAINTAINER }]).execute
  raise 'could not install the test branch protection' unless rule.persisted?

  results = {}
  paths.each do |side, branch|
    if side == 'rust'
      settings['gitaly_address'] = ENV.fetch('FORGE_TEST_GITALY')
      settings['gitaly_token'] = File.read(ENV.fetch('FORGE_TEST_GITALY_TOKEN_FILE')).strip
      Gitlab::GitalyClient.clear_stubs!
    end
    created = submit(project, actor, branch)
    raise "#{side} unexpected branch response: #{created}" unless created[:code] == 302 && created[:sha] == target
    fetched = project.repository.raw_repository.gitaly_commit_client.find_commit("refs/heads/#{branch}")
    raise "#{side} did not read back the created branch" unless fetched&.id == target
    duplicate = submit(project, actor, branch)
    raise 'duplicate changed the existing ref' unless duplicate[:code] == 200 && read_ref(repo_dir, branch) == target
    denied = submit(project, actor, protected.fetch(side))
    raise "#{side} protected branch not rejected: #{denied}" unless denied[:code] == 200 &&
      denied[:error].present? && read_ref(repo_dir, protected.fetch(side)).nil?

    results[side] = { created: created, duplicate: duplicate, protected: denied }
  end
  comparable = ->(side) { side.transform_values { |result| result.except(:ms) } }
  raise "response mismatch: #{results}" unless comparable.call(results['rust']) == comparable.call(results['stock'])

  race_ref = ENV['FORGE_TEST_RACE_REF'].presence || "refs/heads/#{project.default_branch}"
  candidates = project.repository.commits(race_ref, limit: 2).map(&:id)
  raise 'fixture requires two distinct commits' unless candidates.uniq.size == 2
  contenders = candidates.map do |sha|
    Thread.new do
      project.repository.raw_repository.add_branch(race, user: actor, target: sha)
      sha
    rescue Gitlab::Git::Repository::InvalidRef
      nil
    end
  end
  contenders.each { |thread| raise 'concurrent branch creation did not finish' unless thread.join(30) }
  winners = contenders.map(&:value).compact
  raise 'the winning branch ref was overwritten' unless winners == [read_ref(repo_dir, race)] && winners.size == 1

  target_branch = paths.fetch('rust')
  new_target = candidates.first
  _, _, ancestor = Open3.capture3('/opt/gitlab/embedded/bin/git', "--git-dir=#{repo_dir}",
    'merge-base', '--is-ancestor', target, new_target)
  raise 'race fixture must extend the default branch' unless ancestor.success? && new_target != target
  native = project.repository.raw_repository
  native.ff_merge(actor, source_sha: new_target, target_branch: target_branch, target_sha: target)
  raise 'missing native fast-forward' unless read_ref(repo_dir, target_branch) == new_target
  stale = native.ff_merge(actor, source_sha: new_target, target_branch: target_branch, target_sha: target)
  raise 'stale expected reference accepted' unless stale.nil? && read_ref(repo_dir, target_branch) == new_target
  begin
    native.ff_merge(actor, source_sha: target, target_branch: target_branch, target_sha: new_target)
    raise 'non-fast-forward update accepted'
  rescue Gitlab::Git::CommitError
    raise 'non-fast-forward changed the branch' unless read_ref(repo_dir, target_branch) == new_target
  end

  rust = settings.slice('gitaly_address', 'gitaly_token')
  [original, rust].each do |connection|
    settings.merge!(connection)
    Gitlab::GitalyClient.clear_stubs!
    begin
      native.rm_branch(target_branch, user: actor, target_sha: target)
      raise 'deletion accepted a stale expected reference'
    rescue Gitlab::Git::CommandError => error
      raise unless error.cause.is_a?(GRPC::BadStatus) && error.cause.code == GRPC::Core::StatusCodes::FAILED_PRECONDITION
      raise 'stale deletion changed the branch' unless read_ref(repo_dir, target_branch) == new_target
    end
  end
  native.rm_branch(target_branch, user: actor, target_sha: new_target)
  raise 'native deletion left the ref in place' if read_ref(repo_dir, target_branch)

  tag_rule = ProtectedTags::CreateService.new(project, owner, name: "#{nonce}-tag-*-protected",
    create_access_levels_attributes: [{ access_level: Gitlab::Access::MAINTAINER }]).execute
  raise 'could not install test tag protection' unless tag_rule.persisted?
  create_tag = ->(tag, sha) { Tags::CreateService.new(project, actor).execute(tag, sha, nil) }
  delete_tag = ->(tag, sha) do
    request = Gitaly::UserDeleteTagRequest.new(repository: native.gitaly_repository, tag_name: tag,
      user: Gitlab::Git::User.from_gitlab(actor).to_gitaly, expected_old_oid: sha)
    Gitlab::GitalyClient.call(native.storage, :operation_service, :user_delete_tag, request)
  end
  tag_results = { 'stock' => original, 'rust' => rust }.to_h do |side, connection|
    settings.merge!(connection)
    Gitlab::GitalyClient.clear_stubs!
    tag = tag_names.fetch(side)
    created = create_tag.call(tag, target)
    raise "#{side} tag was not created: #{created.except(:tag)}" unless created[:status] == :success &&
      created[:tag].id == target && read_ref(repo_dir, tag, 'tags') == target
    duplicate = create_tag.call(tag, new_target)
    raise "#{side} duplicate was not a conflict: #{duplicate.except(:tag)}" unless duplicate[:http_status] == 409 &&
      read_ref(repo_dir, tag, 'tags') == target
    restricted = tag_names.fetch("#{side}-protected")
    denied = create_tag.call(restricted, target)
    raise "#{side} protected tag was created" unless denied[:status] == :error &&
      read_ref(repo_dir, restricted, 'tags').nil?

    begin
      delete_tag.call(tag, new_target)
      raise "#{side} accepted a stale tag deletion"
    rescue GRPC::BadStatus => error
      raise unless error.code == GRPC::Core::StatusCodes::FAILED_PRECONDITION
      raise "#{side} stale deletion changed the tag" unless read_ref(repo_dir, tag, 'tags') == target
    end
    removed = delete_tag.call(tag, target)
    raise "#{side} did not delete the tag" unless removed.pre_receive_error.empty? &&
      read_ref(repo_dir, tag, 'tags').nil?

    protected_tag = tag_names.fetch("#{side}-delete-protected")
    fixture = Tags::CreateService.new(project, owner).execute(protected_tag, target, nil)
    raise "#{side} could not create protected deletion fixture" unless fixture[:status] == :success
    blocked = Tags::DestroyService.new(project, actor).execute(protected_tag)
    raise "#{side} deleted the protected tag" unless blocked[:status] == :error &&
      read_ref(repo_dir, protected_tag, 'tags') == target
    [side, denied.fetch(:message)]
  end
  raise "protected tag error differs: #{tag_results}" unless tag_results.values.uniq.size == 1

  tag_race = tag_names.fetch('race')
  racers = candidates.map do |sha|
    Thread.new do
      result = create_tag.call(tag_race, sha)
      [result[:status], result[:http_status], sha]
    rescue Gitlab::Git::Repository::InvalidRef
      [:stale, nil, sha]
    end
  end
  racers.each { |thread| raise 'concurrent tag creation did not finish' unless thread.join(30) }
  attempts = racers.map(&:value)
  tag_winners = attempts.select { |status, _, _| status == :success }
  raise 'native tag creation did not preserve a single winner' unless tag_winners.size == 1 &&
    tag_winners.first.last == read_ref(repo_dir, tag_race, 'tags') &&
    attempts.count { |status, code, _| status == :stale || (status == :error && code == 409) } == 1

  user = Gitaly::User.new(gl_id: "user-#{actor.id}", gl_username: actor.username,
    name: 'Tag QA', email: 'tag-qa@example.invalid', timezone: 'America/New_York')
  seconds = Time.utc(2025, 7, 1, 12, 34, 56).to_i
  timestamp = Google::Protobuf::Timestamp.new(seconds: seconds)
  message = "Release fixture\n\n Second line\n"
  create_annotation = ->(name, revision) do
    request = Gitaly::UserCreateTagRequest.new(repository: native.gitaly_repository, tag_name: name,
      user: user, target_revision: revision, message: message, timestamp: timestamp)
    Gitlab::GitalyClient.call(native.storage, :operation_service, :user_create_tag, request).tag
  end
  git = ['/opt/gitlab/embedded/bin/git', "--git-dir=#{repo_dir}"]
  annotated_name = "#{nonce}-tag-annotated"
  nested_name = "#{nonce}-tag-nested"
  parity = { 'stock' => original, 'rust' => rust }.map do |side, connection|
    settings.merge!(connection)
    Gitlab::GitalyClient.clear_stubs!
    results = [[annotated_name, target, 'commit'], [nested_name, annotated_name, 'tag']].map do |name, revision, kind|
      oid = kind == 'tag' ? annotated_refs.fetch(revision) : revision
      tag = create_annotation.call(name, oid)
      annotated_refs[name] = tag.id
      raise "#{side} did not publish the annotated ref" unless read_ref(repo_dir, name, 'tags') == tag.id
      content, _, status = Open3.capture3(*git, 'cat-file', 'tag', tag.id)
      expected = "object #{oid}\ntype #{kind}\ntag #{name}\ntagger Tag QA <tag-qa@example.invalid> #{seconds} -0400\n\n#{message}"
      raise "#{side} annotated Git object differs" unless status.success? && content == expected
      raise "#{side} annotated RPC response differs" unless tag.name == name && tag.target_commit.id == target &&
        tag.message == message && tag.message_size == message.bytesize

      begin
        create_annotation.call(name, new_target)
        raise "#{side} overwrote an annotated tag"
      rescue GRPC::AlreadyExists
        raise "#{side} changed an existing tag" unless read_ref(repo_dir, name, 'tags') == tag.id
      end
      tag.id
    end
    [nested_name, annotated_name].each { |name| delete_tag.call(name, annotated_refs.fetch(name)) }

    restricted = "#{nonce}-tag-annotated-#{side}-protected"
    denied_contents = "object #{target}\ntype commit\ntag #{restricted}\ntagger Tag QA <tag-qa@example.invalid> #{seconds} -0400\n\n#{message}"
    denied_id, _, status = Open3.capture3(*git, 'hash-object', '-t', 'tag', '--stdin', stdin_data: denied_contents)
    raise 'could not compute fixture tag ID' unless status.success?
    begin
      create_annotation.call(restricted, target)
      raise "#{side} created a protected annotation"
    rescue GRPC::PermissionDenied
      _, _, object_status = Open3.capture3(*git, 'cat-file', '-e', denied_id.strip)
      raise "#{side} published denied object or ref" if object_status.success? || read_ref(repo_dir, restricted, 'tags')
    end
    results
  end
  raise 'annotated tag hashes differ between CE and Rust' unless parity.uniq.size == 1

  annotated_race = "#{nonce}-tag-annotated-race"
  racers = candidates.map do |sha|
    Thread.new do
      create_annotation.call(annotated_race, sha).id
    rescue GRPC::AlreadyExists, GRPC::FailedPrecondition
      nil
    end
  end
  annotation_winners = racers.filter_map do |thread|
    raise 'concurrent annotation did not finish' unless thread.join(30)
    thread.value
  end
  annotated_refs[annotated_race] = annotation_winners.first
  raise 'annotation creation did not preserve a single winner' unless annotation_winners.size == 1 &&
    read_ref(repo_dir, annotated_race, 'tags') == annotation_winners.first

  log = File.read(ENV.fetch('FORGE_TEST_GITALY_LOG')).lines.map(&:strip)
  raise 'missing native writes or read' unless log.count('Resolved UserCreateBranch in Rust') == 2 &&
    log.count('Resolved UserFFBranch in Rust') == 1 && log.count('Resolved UserDeleteBranch in Rust') == 1 &&
    log.count('Resolved UserCreateTag in Rust') == 6 && log.count('Resolved UserDeleteTag in Rust') == 3 &&
    log.include?('Resolved FindCommit in Rust')

  member.update!(access_level: Gitlab::Access::REPORTER)
  loader = submit(project, actor, "#{nonce}-reporter")
  raise "reporter cannot access branch creation: #{loader}" unless [403, 404].include?(loader[:code]) &&
    read_ref(repo_dir, "#{nonce}-reporter").nil?

  puts JSON.pretty_generate(project: project.full_path, checked: results, ref_unchanged: target,
    native_create_recorded: true, reporter_denied: true, concurrent_creates: 2, concurrent_winners: winners.size,
    fast_forward_stale_ref_denied: true, non_fast_forward_denied: true,
    delete_stale_ref_denied: true, native_delete_recorded: true,
    lightweight_tag_matches_stock: true, protected_tag_denied: true, tag_duplicate_conflict: true,
    tag_concurrent_winners: tag_winners.size, tag_delete_stale_oid_denied: true,
    tag_delete_protected_denied: true, tag_delete_matching_oid_succeeded: true,
    annotated_tag_and_nested_tag_match_stock_oid_and_response: true,
    protected_annotation_never_published: true, annotation_concurrent_winners: annotation_winners.size,
    tests: 'original CE Rails form and controller')
ensure
  settings.merge!(original)
  Gitlab::GitalyClient.clear_stubs!
  rule&.destroy!
  tag_rule&.destroy!
  tag_names.each_value do |name|
    ref = read_ref(repo_dir, name, 'tags')
    Tags::DestroyService.new(project, owner).execute(name) if [target, *candidates].compact.include?(ref)
  end
  annotated_refs.each do |name, oid|
    Tags::DestroyService.new(project, owner).execute(name) if oid && read_ref(repo_dir, name, 'tags') == oid
  end
  paths.each do |side, branch|
    ref = read_ref(repo_dir, branch)
    expected = side == 'rust' ? [target, new_target].compact : [target]
    project.repository.rm_branch(owner, branch, target_sha: ref) if expected.include?(ref)
  end
  race_ref = read_ref(repo_dir, race)
  project.repository.rm_branch(owner, race, target_sha: race_ref) if candidates&.include?(race_ref)
  member&.destroy!
end
