# Compare the two-phase Gitaly merge RPC on one designated private CE fixture.
require 'open3'
require 'securerandom'
require 'tmpdir'

project = Project.find_by_full_path(ENV.fetch('FORGE_TEST_PROJECT'))
raise 'expected a designated private fixture' unless project&.private? && project.id == Integer(ENV.fetch('FORGE_TEST_PROJECT_ID'))
owner = User.find_by!(username: ENV.fetch('FORGE_TEST_OWNER'))
peer = User.find_by!(username: ENV.fetch('FORGE_TEST_PEER'))
raise 'use a fixture owner and non-member peer' unless Ability.allowed?(owner, :admin_project, project) && !Ability.allowed?(peer, :read_project, project)

repo = project.repository.raw_repository
settings = Gitlab.config.repositories.storages[repo.storage]
original = settings.slice('gitaly_address', 'gitaly_token')
native = { 'gitaly_address' => ENV.fetch('FORGE_TEST_GITALY'),
           'gitaly_token' => File.read(ENV.fetch('FORGE_TEST_GITALY_TOKEN_FILE')).strip }
git = ['/opt/gitlab/embedded/bin/git', "--git-dir=#{ENV.fetch('FORGE_TEST_BARE_REPOSITORY')}"]
issue = "forge-merge-#{SecureRandom.hex(6)}"
references = {}
allowed_tips = []
SHA_ZERO = '0' * 40

def run_git(git, *args, input: '', env: {})
  output, errors, status = Open3.capture3(env, *git, *args, stdin_data: input)
  raise "Git fixture setup failed: #{errors}" unless status.success?

  output.strip
end

def fixture(git, base, path, content, index, label)
  env = { 'GIT_INDEX_FILE' => index }
  blob = run_git(git, 'hash-object', '-w', '--stdin', input: content)
  run_git(git, 'read-tree', base, env: env)
  run_git(git, 'update-index', '--add', '--cacheinfo', "100644,#{blob},#{path}", env: env)
  tree = run_git(git, 'write-tree', env: env)
  run_git(git, '-c', 'user.name=Merge QA', '-c', 'user.email=merge-qa@example.invalid',
    'commit-tree', tree, '-p', base, '-m', label)
end

def run_merge(repo, user, branch, source, expected, label, &decision)
  queue = Gitlab::GitalyClient::QueueEnumerator.new
  response = Gitlab::GitalyClient.call(repo.storage, :operation_service, :user_merge_branch, queue.each)
  queue.push(Gitaly::UserMergeBranchRequest.new(repository: repo.gitaly_repository,
    user: Gitaly::User.new(gl_id: "user-#{user.id}", gl_username: user.username,
      name: 'Merge QA', email: 'merge-qa@example.invalid', timezone: 'America/New_York'),
    branch: branch.b, commit_id: source, expected_old_oid: expected, message: "#{label}\n\nSynthetic fixture\n".b,
    timestamp: Google::Protobuf::Timestamp.new(seconds: Time.utc(2025, 7, 1, 12, 34, 56).to_i), sign: true))
  preview = response.next.commit_id
  queue.push(Gitaly::UserMergeBranchRequest.new(apply: decision.call(preview)))
  queue.close
  applied = response.next.branch_update.commit_id
  begin
    response.next
    raise 'unexpected extra response'
  rescue StopIteration
    raise 'applied a different commit from preview' unless preview == applied
  end
  applied
ensure
  queue&.close
end

def object_exists?(git, oid)
  Open3.capture3(*git, 'cat-file', '-e', oid).last.success?
end

def run_squash(repo, owner, start, finish, label)
  request = Gitaly::UserSquashRequest.new(repository: repo.gitaly_repository,
    user: Gitaly::User.new(gl_id: "user-#{owner.id}", gl_username: owner.username,
      name: 'Squash committer', email: 'committer@example.invalid', timezone: 'Asia/Kolkata'),
    author: Gitaly::User.new(name: 'Author <QA>', email: 'author@example.invalid', timezone: 'America/New_York'),
    start_sha: start, end_sha: finish, commit_message: label.b, sign: true,
    timestamp: Google::Protobuf::Timestamp.new(seconds: Time.utc(2025, 7, 1, 12, 34, 56).to_i))
  Gitlab::GitalyClient.call(repo.storage, :operation_service, :user_squash, request).squash_sha
end

def expect_grpc(code, detail = nil, message: nil)
  yield
  raise "expected gRPC code #{code}"
rescue GRPC::BadStatus => error
  raise unless error.code == code
  raise 'unexpected gRPC message' if message && error.details != message
  return unless detail

  structured = Gitlab::GitalyClient.decode_detailed_error(error)
  raise "unexpected structured error #{structured&.error}" unless structured&.error == detail
  structured
end

begin
  member = project.team.add_developer(peer, current_user: owner)
  base = project.repository.commit(project.default_branch).id
  target, source, conflict = Dir.mktmpdir('forge-merge-fixture') do |dir|
    index = File.join(dir, 'index')
    [fixture(git, base, "#{issue}-target.txt", "target\n", index, 'target'),
     fixture(git, base, "#{issue}-source.txt", "source\n", index, 'source'),
     fixture(git, base, "#{issue}-target.txt", "conflict\n", index, 'conflict')]
  end
  allowed_tips.push(target, source)

  commit_ids = { 'stock' => original, 'rust' => native }.map do |side, settings_for_side|
    settings.merge!(settings_for_side)
    Gitlab::GitalyClient.clear_stubs!
    new_branch = lambda do |suffix|
      branch = "#{issue}-#{side}-#{suffix}"
      ref = "refs/heads/#{branch}"
      run_git(git, 'update-ref', ref, target, SHA_ZERO)
      references[branch] = ref
      [branch, ref]
    end

    branch, ref = new_branch.call('success')
    commit_id = run_merge(repo, owner, branch, source, '', issue) do |preview|
      raise "#{side} moved the target before apply" unless run_git(git, 'rev-parse', ref) == target
      raise 'preview SHA was missing' unless preview.match?(/\A[0-9a-f]{40}\z/)
      allowed_tips << preview
      true
    end
    raise "#{side} did not publish the preview" unless run_git(git, 'rev-parse', ref) == commit_id
    parents = run_git(git, 'show', '-s', '--format=%P', commit_id).split
    raise 'merge parents differ' unless parents == [target, source]
    run_git(git, 'cat-file', '-e', "#{commit_id}:#{issue}-source.txt")
    run_git(git, 'cat-file', '-e', "#{commit_id}:#{issue}-target.txt")

    branch, ref = new_branch.call('abort')
    aborted = nil
    expect_grpc(9) do
      run_merge(repo, owner, branch, source, target, "#{issue} #{side} abort") do |preview|
        aborted = preview
        false
      end
    end
    raise "#{side} published aborted merge" unless aborted && !object_exists?(git, aborted) && run_git(git, 'rev-parse', ref) == target

    branch, ref = new_branch.call('conflict')
    detail = expect_grpc(9, :merge_conflict) do
      run_merge(repo, owner, branch, conflict, target, "#{issue} conflict") { raise 'conflict had a preview' }
    end
    raise "#{side} conflict lost file name" unless detail.merge_conflict.conflicting_files == ["#{issue}-target.txt"]
    raise "#{side} published conflicting merge" unless run_git(git, 'rev-parse', ref) == target

    branch, ref = new_branch.call('race')
    expect_grpc(9, :reference_update) do
      run_merge(repo, owner, branch, source, target, "#{issue} race") do
        run_git(git, 'update-ref', ref, source, target)
        true
      end
    end
    raise "#{side} overwrote a changed target" unless run_git(git, 'rev-parse', ref) == source

    branch, ref = new_branch.call('protected')
    rule = ProtectedBranches::CreateService.new(project, owner, name: branch,
      push_access_levels_attributes: [{ access_level: Gitlab::Access::MAINTAINER }],
      merge_access_levels_attributes: [{ access_level: Gitlab::Access::MAINTAINER }]).execute
    raise 'could not add protected branch fixture' unless rule.persisted?
    begin
      denied = nil
      expect_grpc(7, :access_check) do
        run_merge(repo, peer, branch, source, target, "#{issue} #{side} protected") do |preview|
          denied = preview
          true
        end
      end
      raise "#{side} published a disallowed merge" unless denied && !object_exists?(git, denied) && run_git(git, 'rev-parse', ref) == target
    ensure
      rule.destroy!
    end
    commit_id
  end
  raise 'stock and Rust merge bytes differ' unless commit_ids.uniq.size == 1

  unicode_branch = "#{issue}-λ"
  unicode_ref = "refs/heads/#{unicode_branch}"
  run_git(git, 'update-ref', unicode_ref, target, SHA_ZERO)
  references[unicode_branch] = unicode_ref
  delegated = run_merge(repo, owner, unicode_branch, source, target, "#{issue} delegated") do |preview|
    allowed_tips << preview
    true
  end
  raise 'unsupported native input was not forwarded' unless run_git(git, 'rev-parse', unicode_ref) == delegated

  before_squash = run_git(git, 'show-ref')
  squash_ids = [native, original].map do |settings_for_side|
    settings.merge!(settings_for_side)
    Gitlab::GitalyClient.clear_stubs!
    sid = run_squash(repo, owner, base, source, "#{issue} squash\n\nFixture — squash")
    raise 'squash did not publish the object' unless object_exists?(git, sid)
    raise 'squash parent differs' unless run_git(git, 'show', '-s', '--format=%P', sid) == base
    raise 'squash tree differs' unless run_git(git, 'rev-parse', "#{sid}^{tree}") ==
      run_git(git, 'rev-parse', "#{source}^{tree}")
    divergent = run_squash(repo, owner, target, source, "#{issue} divergent squash")
    raise 'divergent squash lost target or source changes' unless
      object_exists?(git, "#{divergent}:#{issue}-target.txt") && object_exists?(git, "#{divergent}:#{issue}-source.txt")
    raise 'divergent squash has the wrong parent' unless run_git(git, 'show', '-s', '--format=%P', divergent) == target
    object_count = run_git(git, 'count-objects', '-v')
    detail = expect_grpc(9, :rebase_conflict, message: 'squashing commits: merge: there are conflicting files') do
      run_squash(repo, owner, target, conflict, "#{issue} conflicting squash")
    end.rebase_conflict
    raise 'squash conflict lost file or commit IDs' unless detail.conflicting_files == ["#{issue}-target.txt"] &&
      detail.conflicting_commit_ids == [target, conflict]
    raise 'squash made conflict objects visible' unless run_git(git, 'count-objects', '-v') == object_count
    [sid, divergent]
  end
  raise 'stock and Rust squash bytes differ' unless squash_ids.uniq.size == 1
  raise 'squash moved a reference' unless run_git(git, 'show-ref') == before_squash

  log = File.read(ENV.fetch('FORGE_TEST_GITALY_LOG')).lines.map(&:strip)
  raise 'merge did not execute in Rust' unless log.count('Resolved UserMergeBranch in Rust') == 1
  raise 'expected both squash commits and the conflict to execute in Rust' unless log.count('Resolved UserSquash in Rust') == 3
  puts JSON.pretty_generate(same_merge_commit: true, both_parents_and_changes: true,
    unchanged_before_apply: true, aborted_object_never_published: true, structured_conflict: true,
    stale_target_preserved: true, protected_target_does_not_publish: true, native_confirmed: true,
    unsupported_native_ref_forwarded_as_stream: true, squash_sha_identical: true,
    squash_leaves_refs_unchanged: true, native_divergent_squash_sha_identical: true,
    native_squash_conflict_matches_stock: true, conflict_objects_never_published: true)
ensure
  settings.merge!(original)
  Gitlab::GitalyClient.clear_stubs!
  references.each_value do |ref|
    tip = Open3.capture3(*git, 'rev-parse', '--verify', ref).first.strip
    run_git(git, 'update-ref', '-d', ref, tip) if allowed_tips.include?(tip)
  end
  member&.destroy!
end
