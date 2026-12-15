# Run with the original Gitaly client from the pinned GitLab CE package.
require 'gitaly'
require 'json'
require 'openssl'

original, proxy, relative_path, other_path, mode, token_file = ARGV
abort 'expected two Gitaly sockets and two existing project paths' unless other_path
channel_args = { 'grpc.default_authority' => 'localhost' }
stock = Gitaly::CommitService::Stub.new("unix:#{original}", :this_channel_is_insecure, channel_args: channel_args)
native = Gitaly::CommitService::Stub.new("unix:#{proxy}", :this_channel_is_insecure, channel_args: channel_args)
repo = Gitaly::Repository.new(storage_name: 'default', relative_path: relative_path)
other = Gitaly::Repository.new(storage_name: 'default', relative_path: other_path)

def find(stub, repository, revision, trailers: false, metadata: {})
  request = Gitaly::FindCommitRequest.new(repository: repository, revision: revision.b, trailers: trailers)
  operation = stub.find_commit(request, metadata: metadata, return_op: true, deadline: Time.now + 8)
  result = operation.execute
  [result, operation.metadata.fetch('x-forge-gitaly', nil)]
end

def expect_same(stock, native, repository, revision, routed:, trailers: false, metadata: {})
  expected, = find(stock, repository, revision, trailers: trailers, metadata: metadata)
  actual, marker = find(native, repository, revision, trailers: trailers, metadata: metadata)
  raise "protobuf mismatch for #{revision}" unless expected == actual
  raise "unexpected route for #{revision}" unless (marker == 'rust') == routed

  actual
end

if mode == 'token'
  now = Time.now.to_i.to_s
  digest = OpenSSL::HMAC.hexdigest('SHA256', File.read(token_file).strip, now)
  auth = { 'authorization' => "Bearer v2.#{digest}.#{now}" }
  expect_same(stock, native, repo, 'HEAD', routed: true, metadata: auth)
  stale = (Time.now.to_i - 60).to_s
  stale_digest = OpenSSL::HMAC.hexdigest('SHA256', File.read(token_file).strip, stale)
  [{}, { 'authorization' => "Bearer v2.invalid.#{now}" },
   { 'authorization' => "Bearer v2.#{stale_digest}.#{stale}" }].each do |metadata|
    begin
      find(native, repo, 'HEAD', metadata: metadata)
      raise 'Gitaly proxy admitted an unsigned, invalid or stale request'
    rescue GRPC::Unauthenticated
      # Expected before any repository or original Gitaly access.
    end
  end
  puts JSON.generate(valid_token_uses_rust: true, absent_invalid_and_stale_tokens_denied: true)
  exit
end

head = expect_same(stock, native, repo, 'HEAD', routed: true).commit
raise 'expected a real commit with author and tree' unless head&.author && !head.tree_id.empty?
expect_same(stock, native, repo, head.id, routed: true)
expect_same(stock, native, repo, 'refs/heads/main', routed: true)
missing = expect_same(stock, native, repo, 'forge-gitaly-revision-not-found', routed: true)
raise 'expected a missing commit' if missing.commit
expect_same(stock, native, repo, 'HEAD~1', routed: false)
expect_same(stock, native, repo, 'HEAD', routed: false, trailers: true)
expect_same(stock, native, other, 'HEAD', routed: false)

def history(stub, request)
  operation = stub.find_commits(request, return_op: true, deadline: Time.now + 8)
  commits = operation.execute.flat_map(&:commits)
  marker = operation.metadata&.fetch('x-forge-gitaly', nil) || operation.trailing_metadata&.fetch('x-forge-gitaly', nil)
  [commits, marker]
end

def history_same(stock, native, request, should_use_rust)
  expected, = history(stock, request)
  actual, route = history(native, request)
  raise 'history page differs from stock' unless expected == actual
  raise 'unexpected history path' unless (route == 'rust') == should_use_rust
  actual
end

def history_request(repository, limit: 2, **options)
  revision = ENV.fetch('FORGE_TEST_REF', 'refs/heads/main')
  Gitaly::FindCommitsRequest.new(repository: repository, revision: revision.b, limit: limit,
                                disable_walk: true, **options)
end

page = history_request(repo)
expected = history_same(stock, native, page, true)
raise 'empty history test repository' if expected.empty?
next_page = history_same(stock, native, history_request(repo, offset: 1), true)
raise 'expected a distinct next history page' if ENV['FORGE_TEST_REF'] && (next_page.empty? || next_page == expected)
scoped = history_request(repo, paths: ['README.md'.b], global_options: Gitaly::GlobalOptions.new(literal_pathspecs: true))
raise 'missing path-specific history' if history_same(stock, native, scoped, true).empty?
raise 'offset beyond history returned objects' unless history_same(stock, native, history_request(repo, offset: 9000), true).empty?
history_same(stock, native, history_request(repo, order: :TOPO, first_parent: true, skip_merges: true), true)
history_same(stock, native, history_request(repo, trailers: true), false)

all, = history(stock, history_request(repo, limit: 16))
first, last = all.first, all.last
first_date, last_date = first.committer.date.seconds, last.committer.date.seconds
time = Google::Protobuf::Timestamp.new(seconds: first_date > last_date ? (first_date + last_date) / 2 : first_date - 1)
newer = history_same(stock, native, history_request(repo, limit: 16, after: time), true)
older = history_same(stock, native, history_request(repo, limit: 16, before: time), true)
raise 'date filters lost commits' unless (newer + older).map(&:id).uniq.sort == all.map(&:id).sort
by_author = history_same(stock, native, history_request(repo, limit: 16, author: first.author.name), true)
raise 'missing author matches' unless by_author.include?(first)

follow_checked = ENV.fetch('FORGE_TEST_FOLLOW_PATH', '')
unless follow_checked.empty?
  options = { paths: [follow_checked.b], follow: true, offset: 1, limit: 1,
              global_options: Gitaly::GlobalOptions.new(literal_pathspecs: true) }
  followed = history_same(stock, native, history_request(repo, **options), true)
  raise 'pagination did not cross the rename' if followed.empty?
end

def list_commits(stub, request)
  operation = stub.list_commits(request, return_op: true, deadline: Time.now + 8)
  messages = operation.execute.to_a
  cursor = messages.filter_map { |message| message.pagination_cursor&.next_cursor }.last
  marker = operation.metadata&.fetch('x-forge-gitaly', nil) || operation.trailing_metadata&.fetch('x-forge-gitaly', nil)
  [messages.flat_map(&:commits), cursor, marker]
end

def list_request(repository, limit: 2, cursor: '', revision: ENV.fetch('FORGE_TEST_REF', 'refs/heads/main'), **options)
  pagination = Gitaly::PaginationParameter.new(limit: limit, page_token: cursor)
  Gitaly::ListCommitsRequest.new(repository: repository, revisions: [revision], pagination_params: pagination, **options)
end

def list_same(stock, native, request, routed: true)
  expected, cursor, = list_commits(stock, request)
  actual, native_cursor, marker = list_commits(native, request)
  raise 'cursor page differs from original' unless expected == actual && cursor == native_cursor
  raise 'unexpected cursor page route' unless (marker == 'rust') == routed
  [actual, native_cursor]
end

list_page = list_request(repo, limit: 1)
listed, cursor = list_same(stock, native, list_page)
raise 'missing ListCommits cursor' unless listed.size == 1 && cursor && !cursor.empty?
listed_next, next_cursor = list_same(stock, native, list_request(repo, cursor: cursor))
raise 'cursor page did not advance' unless !listed_next.empty? && listed.first.id != listed_next.first.id
legacy = list_same(stock, native, list_request(repo, cursor: listed.first.id))
raise 'legacy commit ID navigation differs' unless legacy == [listed_next, next_cursor]
raise 'unexpected results for missing cursor' unless list_same(stock, native, list_request(repo, cursor: '0' * 40)) == [[], nil]
listing_by_author = list_same(stock, native, list_request(repo, author: first.author.name.downcase.b, ignore_case: true))
raise 'case-insensitive author did not match' unless listing_by_author.first.include?(first)
list_same(stock, native, list_request(repo, before: time, order: :DATE))
matching, = list_same(stock, native, list_request(repo, commit_message_patterns: ['readme'.b], ignore_case: true))
raise 'case-insensitive message search missed README' unless matching.any? { |commit| commit.subject.match?(/readme/i) }
list_same(stock, native, list_request(repo, reverse: true), routed: false)
list_same(stock, native, list_request(other, revision: 'HEAD'), routed: false)
unless follow_checked.empty?
  options = { paths: [follow_checked.b], follow: true, limit: 1,
              global_options: Gitaly::GlobalOptions.new(literal_pathspecs: true) }
  _rename, rename_cursor = list_same(stock, native, list_request(repo, **options))
  raise 'missing rename cursor' unless rename_cursor
  previous, = list_same(stock, native, list_request(repo, cursor: rename_cursor, **options))
  raise 'cursor did not cross the rename' if previous.empty?
end

def statistics(stub, repository, revision)
  request = Gitaly::CommitStatsRequest.new(repository: repository, revision: revision.b)
  operation = stub.commit_stats(request, return_op: true, deadline: Time.now + 8)
  stats = operation.execute
  [stats, operation.metadata.fetch('x-forge-gitaly', nil)]
end

def stats_same(stock, native, repository, revision, routed: true)
  expected, = statistics(stock, repository, revision)
  actual, marker = statistics(native, repository, revision)
  raise 'commit statistics differ or used the wrong route' unless expected == actual && (marker == 'rust') == routed
  actual
end

stats_same(stock, native, repo, 'HEAD')
root = stats_same(stock, native, repo, all.last.id)
raise 'expected committed files in the root fixture' unless root.files.positive?
stats_same(stock, native, other, 'HEAD', routed: false)
stats_exact = 2
if (binary = all.find { |commit| commit.subject == 'Add binary fixture for commit statistics' })
  record = stats_same(stock, native, repo, binary.id)
  raise 'binary file changed line totals' unless record.files == 1 && record.additions.zero? && record.deletions.zero?
  stats_exact += 1
end
if (merge = all.find { |commit| commit.parent_ids.size > 1 })
  record = stats_same(stock, native, repo, merge.id)
  raise 'merge commit was not compared to its first parent' unless record.files.positive?
  stats_exact += 1
end

def measurement(samples)
  sorted = samples.sort
  { p50_ms: sorted.fetch((0.50 * sorted.size).ceil - 1).round(3),
    p95_ms: sorted.fetch((0.95 * sorted.size).ceil - 1).round(3) }
end

def measure_cursor(servers, repository, ref, count)
  stock, native = servers.values_at(:original, :through_rust)
  _, cursor = list_same(stock, native, list_request(repository, revision: ref, limit: 40))
  raise 'large cursor fixture lacks a second page' unless cursor

  request = list_request(repository, revision: ref, limit: 40, cursor: cursor)
  expected, next_token = list_same(stock, native, request)
  raise 'expected 40 commits and another page in the cursor fixture' unless expected.size == 40 && next_token

  samples = servers.transform_values { [] }
  10.times { servers.each_value { |stub| list_commits(stub, request) } }
  100.times do |index|
    (index.even? ? servers.to_a : servers.to_a.reverse).each do |label, stub|
      start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
      commits, token, marker = list_commits(stub, request)
      samples.fetch(label).push((Process.clock_gettime(Process::CLOCK_MONOTONIC) - start) * 1_000)
      raise 'different second page or cursor in benchmark' unless commits == expected && token == next_token && (marker == 'rust') == (label == :through_rust)
    end
  end
  { fixture_commit_count: count, page: 2, per_page: 40, warmups_per_server: 10, samples_per_server: 100,
    latency: samples.transform_values { |items| measurement(items) } }
end

servers = { original: stock, through_rust: native }
samples = { original: [], through_rust: [] }
history_samples = { original: [], through_rust: [] }
list_samples = { original: [], through_rust: [] }
10.times { servers.each_value { |stub| find(stub, repo, head.id) } }
10.times { servers.each_value { |stub| history(stub, page) } }
10.times { servers.each_value { |stub| list_commits(stub, list_page) } }
100.times do |index|
  (index.even? ? servers.to_a : servers.to_a.reverse).each do |label, stub|
    start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    result, marker = find(stub, repo, head.id)
    elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - start
    raise 'benchmark returned a different commit or route' unless result.commit == head && (marker == 'rust') == (label == :through_rust)
    samples.fetch(label).push(elapsed * 1_000)
    start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    list, marker = history(stub, page)
    elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - start
    raise 'benchmark history differed' unless list == expected && (marker == 'rust') == (label == :through_rust)
    history_samples.fetch(label).push(elapsed * 1_000)
    start = Process.clock_gettime(Process::CLOCK_MONOTONIC)
    list, next_token, marker = list_commits(stub, list_page)
    elapsed = Process.clock_gettime(Process::CLOCK_MONOTONIC) - start
    raise 'benchmark ListCommits differed' unless list == listed && next_token == cursor && (marker == 'rust') == (label == :through_rust)
    list_samples.fetch(label).push(elapsed * 1_000)
  end
end

report = { gitaly: '19.6.2-g0682947', client: GRPC::VERSION, native_exact: 4, fallback_exact: 3,
           native_history_exact: follow_checked.empty? ? 8 : 9, rename_offset_exact: !follow_checked.empty?,
           native_commit_stats_exact: stats_exact, cross_project_stats_delegated: true,
           native_list_commits_exact: follow_checked.empty? ? 7 : 9, list_fallback_exact: 2,
           streamed_fallback_exact: true, samples_per_server: 100, warmups_per_server: 10,
           method: 'same repository, warmed persistent Ruby gRPC channels, Unix sockets, sequential and interleaved',
           latency: samples.transform_values { |items| measurement(items) },
           history_latency: history_samples.transform_values { |items| measurement(items) },
           list_latency: list_samples.transform_values { |items| measurement(items) } }
unless (cursor_ref = ENV.fetch('FORGE_CURSOR_BENCH_REF', '')).empty?
  report[:cursor_benchmark] = measure_cursor(servers, repo, cursor_ref, Integer(ENV.fetch('FORGE_CURSOR_BENCH_COUNT')))
end
puts JSON.pretty_generate(report)
