# frozen_string_literal: true

# Optional adapter for the pinned CE Rails process. Stock controllers still own
# sessions, CSRF, strong parameters, validation messages, and responses.
require 'socket'
require 'timeout'

module ForgeCeProfile
  FIELDS = %w[
    bio job_title location pronouns pronunciation company website_url linkedin twitter discord
    bluesky mastodon github orcid
  ].freeze
  UNCHANGED_FORM_FIELDS = %w[
    name email commit_email public_email timezone include_private_contributions achievements_enabled
    email_otp_required_as_boolean
  ].freeze
  REQUEST_KEY = :forge_ce_profile_request

  def self.install(socket:, user_id:)
    @socket = socket
    @user_id = Integer(user_id)
    UserSettings::ProfilesController.prepend(Controller)
    Users::UpdateService.prepend(Service)
  end

  def self.allowed?(actor, target)
    actor && target && actor.id == @user_id && actor.id == target.id && actor.active?
  end

  def self.update(user_id, changes, private_profile: nil)
    Timeout.timeout(6) do
      UNIXSocket.open(@socket) do |client|
        payload = { user_id: user_id, changes: changes }
        payload[:private_profile] = private_profile if private_profile
        client.write(JSON.generate(payload) + "\n")
        JSON.parse(client.gets(1024) || 'null')
      end
    end
  rescue IOError, SystemCallError, Timeout::Error, JSON::ParserError
    'unavailable'
  end

  module Controller
    def update
      return super unless ForgeCeProfile.allowed?(current_user, current_user)

      ActiveSupport::IsolatedExecutionState[REQUEST_KEY] = request
      begin
        super
      ensure
        ActiveSupport::IsolatedExecutionState.delete(REQUEST_KEY)
      end
    end
  end

  module Service
    def execute(validate: true, check_password: false, &block)
      request = ActiveSupport::IsolatedExecutionState[REQUEST_KEY]
      return super unless request && validate && check_password && !block &&
        ForgeCeProfile.allowed?(@current_user, @user) && @identity_params.empty? && synced_attributes.empty?

      candidate = User.find(@user.id)
      detail = candidate.user_detail
      return super unless detail&.persisted? && candidate.incoming_email_token.present? && unchanged_profile_form?(candidate)

      profile = @params.to_h.stringify_keys.slice(*FIELDS)
      return super if profile.values.any? { |value| !value.nil? && !value.is_a?(String) }

      detail.assign_attributes(profile)
      candidate.private_profile = @params[:private_profile] if @params.key?(:private_profile)
      candidate.set_email_otp_required_after_based_on_restrictions
      return super unless candidate.valid? && detail.valid?
      return super if (candidate.changed - ['private_profile']).any? || (detail.changed - FIELDS).any?
      return super if (candidate.changed + detail.changed).any? { |key| candidate.read_only_attribute?(key.to_sym) }
      return super unless candidate.changed? || detail.changed?

      changes = detail.changes.transform_values { |before, after| { before: before, after: after } }
      privacy = candidate.changes.fetch('private_profile', nil)
      return super if privacy && !privacy.all? { |value| value == true || value == false }

      privacy = { before: privacy[0], after: privacy[1] } if privacy
      case ForgeCeProfile.update(candidate.id, changes, private_profile: privacy)
      when 'saved'
        @user.reload
        request.env['forge.ce_profile_write'] = 'rust'
        after_update(true)
      when 'conflict'
        error(s_('Profiles|The profile changed while you were editing it. Reload and try again.'))
      else
        error(s_('Profiles|The profile could not be saved. Reload to check the current values.'))
      end
    end

    private

    def unchanged_profile_form?(candidate)
      if @status_params
        return false if candidate.status || @status_params[:message].present? || @status_params[:emoji].present?
        return false unless @status_params[:availability].blank? || @status_params[:availability] == 'not_set'
      end

      fields = @params.to_h.stringify_keys.except(*FIELDS, 'private_profile')
      return false unless (fields.keys - UNCHANGED_FORM_FIELDS).empty?

      fields.all? do |field, proposed|
        next false unless proposed.nil? || proposed.is_a?(String) || proposed == true || proposed == false

        current = candidate.public_send(field)
        case current
        when true, false
          ActiveModel::Type::Boolean.new.cast(proposed) == current
        else
          proposed.to_s == current.to_s
        end
      end
    end
  end
end
