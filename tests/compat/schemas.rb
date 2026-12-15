# Validate with the Ruby library/version used by this release of GitLab.
require 'json'
require 'rubygems'
require 'json_schemer'
require 'pathname'

abort 'Expected json_schemer 2.4.0 (GitLab CE 19.6.2)' unless JSONSchemer::VERSION == '2.4.0'
root = Pathname.new(ARGV.fetch(0)).realpath
checks = JSON.parse(STDIN.read).map do |entry|
  body = entry.delete('body')
  errors = if entry.fetch('http') != entry.fetch('expected_http', 200) ||
              body.nil? || (body == [] && !entry.fetch('allow_empty', false))
             ['Expected HTTP 200 and seeded data']
           else
             file = root.join(entry.fetch('schema')).realpath
             raise 'Unexpected schema path' unless file.to_s.start_with?(root.to_s + '/')
             JSONSchemer.schema(file).validate(body).map { |err| err.fetch('error') }
           end
  entry.merge('errors' => errors)
end
puts JSON.generate(checks)
