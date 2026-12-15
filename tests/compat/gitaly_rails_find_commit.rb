# Execute with the pinned GitLab CE `gitlab-rails runner`, in a separate process.
require 'warden/test/helpers'

def commit_list(query, variables, actor)
  result = GitlabSchema.execute(query, variables: variables, context: { current_user: actor }).to_h
  raise 'commit list GraphQL returned errors' if result['errors'].present?

  result.dig('data', 'project', 'repository', 'commits')
end

def history_page(project, ref, actor)
  session = ActionDispatch::Integration::Session.new(Rails.application)
  session.host!(Gitlab.host_with_port)
  session.https!(Gitlab.config.gitlab.https)
  Warden.on_next_request { |proxy| proxy.set_user(actor, scope: :user) }
  session.get("/#{project.full_path}/-/commits/#{ref}", params: { limit: 2, offset: 1 })
  raise "original history controller returned #{session.response.status}" unless session.response.status == 200

  html = Nokogiri::HTML(session.response.body)
  shell = html.at_css('#js-commit-list')
  raise 'original history mount point is missing' unless shell

  shell.attribute_nodes.filter_map { |attr| [attr.name, attr.value] if attr.name.start_with?('data-') }.to_h
       .except('data-commits-feed-path') # Contains a sessionless token.
end

def history_frontend(query, project, revision, actor)
  ref = revision.delete_prefix('refs/heads/')
  visible = { 'projectPath' => project.full_path, 'ref' => ref, 'pipelineRef' => ref, 'first' => 2 }
  page = commit_list(query, visible, actor)
  raise 'fixture requires another page of commits' unless page.dig('pageInfo', 'hasNextPage')

  cursor = page.dig('pageInfo', 'endCursor')
  next_page = commit_list(query, visible.merge('after' => cursor), actor)
  raise 'second commit page is empty' unless next_page['nodes'].present?
  latest = page['nodes'].first
  keyword = latest['title'][/[a-z]{3,}/i]
  raise 'fixture needs a searchable commit title' unless keyword

  filtered = commit_list(query, visible.merge('query' => keyword.downcase), actor)
  raise 'commit message search missed the newest commit' unless filtered['nodes'].first['sha'] == latest['sha']
  raise 'private commit list visible anonymously' if commit_list(query, visible, nil)

  [history_page(project, ref, actor), page, next_page, filtered]
end

project = Project.find_by_full_path(ENV.fetch('FORGE_TEST_PROJECT'))
raise 'missing test project' unless project

repository = project.repository.raw_repository
stock = repository.gitaly_commit_client.find_commit('HEAD')
raise 'missing original commit' unless stock&.id.present?
revision = ENV.fetch('FORGE_TEST_REF', 'refs/heads/main')
stock_history = project.repository.commits(revision, limit: 2).map(&:id)
raise 'missing original history' if stock_history.empty?
stock_stats = repository.gitaly_commit_client.commit_stats(revision)
query_path = File.join(__dir__, 'commit-list.graphql')
query = File.read(query_path) if File.exist?(query_path)
if query
  raise 'expected a private project' unless project.private?

  actor = project.owner.is_a?(User) ? project.owner : project.owners.first
  raise 'missing test project owner' unless actor

  Warden.test_mode!
  stock_frontend = history_frontend(query, project, revision, actor)
end

settings = Gitlab.config.repositories.storages[repository.storage]
settings['gitaly_address'] = ENV.fetch('FORGE_TEST_GITALY')
settings['gitaly_token'] = File.read(ENV.fetch('FORGE_TEST_GITALY_TOKEN_FILE')).strip
Gitlab::GitalyClient.clear_stubs!
forked = repository.gitaly_commit_client.find_commit('HEAD')
raise 'different response to original Rails Gitaly client' unless stock == forked
forked_history = project.repository.commits(revision, limit: 2).map(&:id)
raise 'different response to Rails project commit list' unless stock_history == forked_history
forked_stats = repository.gitaly_commit_client.commit_stats(revision)
raise 'different commit statistics in the original Rails client' unless stock_stats == forked_stats

report = { original_rails_client_exact: true, original_rails_history_exact: true, original_rails_stats_exact: true }
if query
  log = ENV.fetch('FORGE_TEST_GITALY_LOG')
  before = File.size(log)
  native_frontend = history_frontend(query, project, revision, actor)
  raise 'different original HTML or commit list GraphQL' unless native_frontend == stock_frontend
  native_calls = File.binread(log, nil, before).lines.map(&:strip)
  raise "frontend GraphQL did not use ListCommits in Rust: #{native_calls}" unless native_calls.count('Resolved ListCommits in Rust') >= 3

  report[:original_history_html] = true
  report[:native_find_commits_during_frontend] = native_calls.include?('Resolved FindCommits in Rust')
  report[:original_commit_list_graphql_pages] = 2
  report[:original_commit_list_graphql_search] = true
  report[:anonymous_private_read_denied] = true
  puts 'Original history controller and unmodified commit list GraphQL pages and search matched, including private access'
end

puts 'Original Rails repository client received the same commit, history and statistics'
File.write(ENV.fetch('FORGE_TEST_GITALY_REPORT'), JSON.generate(report))
