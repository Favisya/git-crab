# frozen_string_literal: true

# Read a small allowlist of original RSpec metadata when enumerating declarations.
require 'json'
require 'rspec/core/formatters'

class GitRustQAMetadata
  RSpec::Core::Formatters.register self, :stop

  TAGS = %i[orchestrated geo object_storage external_api_calls requires_admin requires_git_protocol_v2
            requires_praefect skip_signup_disabled skip_live_env skip_dedicated skip_cells skip_fips_env
            smtp registry gitaly_cluster repository_storage jira github ldap oauth].freeze

  def initialize(output)
    @output = output
  end

  def stop(notification)
    rows = notification.notifications.map do |event|
      example = event.example
      metadata = example.metadata
      flag = metadata[:feature_flag]
      flag = flag.slice(:name, :scope) if flag.is_a?(Hash)
      pending = example.execution_result.pending_message
      quarantine = metadata[:quarantine]
      {
        id: example.id,
        full_description: example.full_description,
        line: metadata[:line_number],
        feature_category: metadata[:feature_category],
        feature_flag: flag,
        declared_tags: TAGS.select { |tag| metadata[tag] },
        environment: metadata.slice(:only, :except).transform_values { |value| condition(value) },
        quarantine: quarantine.is_a?(Hash) ? quarantine.slice(:issue) : quarantine,
        status: example.execution_result.status,
        pending_message: pending
      }
    end
    @output.write(JSON.pretty_generate(rows))
    @output.puts
  end

  private

  def condition(value)
    case value
    when Proc
      file, line = value.source_location
      { file: file.delete_prefix("#{Dir.pwd}/").delete_prefix('./'), line: line }
    when Hash
      value.transform_values { |item| condition(item) }
    when Array
      value.map { |item| condition(item) }
    else
      value
    end
  end
end
