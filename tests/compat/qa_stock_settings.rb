# frozen_string_literal: true

require 'json'

flags = ENV.fetch('QA_INVENTORY_FLAGS').split(',')
abort 'Expected comma-separated QA feature flag names' unless flags.all? { |name| name.match?(/\A[a-z][a-z0-9_]*\z/) }

object_types = %i[artifacts lfs uploads packages external_diffs terraform_state dependency_proxy ci_secure_files]
object_storage = object_types.to_h { |name| [name, !!Gitlab.config.public_send(name).object_store.enabled] }
mail = ActionMailer::Base
mailer = mail.delivery_method
sendmail_present = mailer == :sendmail && File.executable?(mail.sendmail_settings.fetch(:location))
storages = Gitlab.config.repositories.storages
local_git = storages.any? && storages.values.all? { |storage| storage['gitaly_address'].to_s.start_with?('unix:') }

puts JSON.generate({
  version: Gitlab::VERSION,
  revision: Gitlab.revision,
  enterprise: Gitlab.ee?,
  feature_flags: flags.to_h { |name| [name, Feature.enabled?(name.to_sym)] },
  flag_observation: 'Global evaluation without project, user or group actors. See declaration scope for actor-specific runs.',
  lab_services: {
    container_registry: Gitlab.config.registry.enabled ? 'enabled' : 'disabled',
    object_storage: object_storage.any? { |_, enabled| enabled } ? 'enabled_for_some_types' : 'disabled',
    mail: mailer == :sendmail && !sendmail_present ? 'sendmail_executable_absent' : mailer.to_s,
    pages: Gitlab.config.pages.enabled ? 'enabled' : 'disabled',
    gitaly: local_git ? 'local_unix_socket' : 'remote_or_unknown',
    additional_repository_storage: storages.size > 1 ? 'configured' : 'not_configured'
  },
  service_source: { object_types: object_storage, repository_storage_count: storages.size }
})
