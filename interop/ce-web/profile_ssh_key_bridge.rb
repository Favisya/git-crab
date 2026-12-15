# frozen_string_literal: true

require 'fiddle'

module ForgeCeProfileSshKey
  SCOPE_KEY = :forge_ce_profile_ssh_key

  def self.install(library:, user_id:, key_id:)
    @user_id, @key_id = [user_id, key_id].map { |id| Integer(id) }
    @library = Fiddle.dlopen(library)
    @writer = Fiddle::Function.new(@library['forge_delete_ce_profile_ssh_key'],
      [Fiddle::TYPE_INT, Fiddle::TYPE_VOIDP], Fiddle::TYPE_INT)
    UserSettings::SshKeysController.prepend(Controller)
    Key.singleton_class.prepend(Persistence)
  end

  def self.selected?(actor, key_id)
    return false unless actor&.active? && actor.id == @user_id && key_id.to_s == @key_id.to_s

    key = actor.keys.find_by(id: @key_id)
    key.instance_of?(Key) && key.auth?
  end

  def self.with_scope(env)
    previous = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
    ActiveSupport::IsolatedExecutionState[SCOPE_KEY] = env
    yield
  ensure
    ActiveSupport::IsolatedExecutionState[SCOPE_KEY] = previous
  end

  def self.delete(connection, constraints, env)
    return unless constraints == { 'id' => @key_id } && connection.transaction_open?

    binds = { 'user_id' => @user_id, 'id' => @key_id }.map do |column, value|
      ActiveRecord::Relation::QueryAttribute.new(column, value, Key.type_for_attribute(column))
    end
    query = nil
    callback = Fiddle::Closure::BlockCaller.new(Fiddle::TYPE_INT, [Fiddle::TYPE_VOIDP, Fiddle::TYPE_SIZE_T]) do |data, length|
      query = data[0, length]
      0
    end
    raise 'Rust refused a scoped SSH key deletion' unless @writer.call(0, callback).zero? && query

    count = connection.delete(query, 'Rust SSH Key Delete', binds)
    raise ActiveRecord::RecordNotFound, 'Scoped SSH key no longer matches' if count.zero?
    raise 'invalid scoped Rust SSH key deletion count' unless count == 1

    env['forge.ce_profile_ssh_key_delete'] = 'rust'
    count
  end

  module Controller
    def destroy
      return super unless ForgeCeProfileSshKey.selected?(current_user, params[:id])

      ForgeCeProfileSshKey.with_scope(request.env) { super }
    end
  end

  module Persistence
    def _delete_record(constraints)
      env = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
      return super unless env && self == Key && !build_default_constraint && !global_current_scope

      with_connection { |connection| ForgeCeProfileSshKey.delete(connection, constraints, env) } || super
    end
  end
end
