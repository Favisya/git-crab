# Export installed Grape route signatures from the target CE via gitlab-rails runner.
require 'json'

abort "Expected GitLab FOSS CE 19.6.2" unless Gitlab::VERSION == '19.6.2' && !Gitlab.ee?

metadata = Hash.new { |hash, route| hash[route] = [] }
routes = API::API.routes.filter_map do |route|
  next unless Array(route.version).include?('v4')
  next if route.request_method == '*'

  signature = [route.request_method, route.path.delete_prefix('/api/:version').delete_suffix('(.:format)')]
  if ENV['FORGE_ROUTE_METADATA'] == '1'
    endpoint = route.app
    owner = endpoint.options[:for]
    file, line = endpoint.source&.source_location
    source = file&.delete_prefix("#{Rails.root}/")
    source = nil unless source&.start_with?('lib/api/')
    metadata[signature] << {
      owner: owner&.name,
      source: source,
      line: source && line,
      feature_category: owner.try(:feature_category_for_app, endpoint),
      description: route.description,
      lifecycle: route.settings[:lifecycle],
      openapi_hidden_reason: route.settings[:openapi_hidden_reason],
      job_token_allowed: route.settings.dig(:authentication, :job_token_allowed),
      authorization: route.settings[:authorization]&.slice(:permissions, :boundary_type, :job_token_policies,
        :skip_granular_token_authorization)
    }.compact
  end
  signature
end.uniq.sort

report = { version: Gitlab::VERSION, release: "CE", revision: Gitlab.revision, routes: routes }
report[:route_metadata] = routes.map { |method, path| [method, path, metadata[[method, path]].uniq] } unless metadata.empty?
puts JSON.generate(report)
