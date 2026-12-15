# frozen_string_literal: true

require 'fiddle'

module ForgeCeProfileStatus
  COLUMNS = %w[emoji message availability clear_status_at message_html cached_markdown_version].freeze
  SCOPE_KEY = :forge_ce_profile_status
  OBSERVER_KEY = :forge_ce_profile_status_observer

  def self.install(library:, user_id:)
    @user_id = Integer(user_id)
    @library = Fiddle.dlopen(library)
    @writers = %i[insert update delete].to_h do |operation|
      [operation, Fiddle::Function.new(@library["forge_#{operation}_ce_user_status"],
        [Fiddle::TYPE_INT, Fiddle::TYPE_VOIDP], Fiddle::TYPE_INT)]
    end
    ::Users::SetStatusService.prepend(Service)
    ::UserStatus.singleton_class.prepend(Persistence)
  end

  def self.selected?(actor, target)
    actor&.active? && target && actor.id == @user_id && target.id == @user_id
  end

  def self.with_scope(operation)
    prior = ActiveSupport::IsolatedExecutionState[SCOPE_KEY]
    ActiveSupport::IsolatedExecutionState[SCOPE_KEY] = operation
    yield
  ensure
    ActiveSupport::IsolatedExecutionState[SCOPE_KEY] = prior
  end

  def self.observe(callback)
    prior = ActiveSupport::IsolatedExecutionState[OBSERVER_KEY]
    ActiveSupport::IsolatedExecutionState[OBSERVER_KEY] = callback
    yield
  ensure
    ActiveSupport::IsolatedExecutionState[OBSERVER_KEY] = prior
  end

  def self.insert(connection, values, returning)
    return unless returning == ['user_id'] && values['user_id']&.value == @user_id && connection.transaction_open?

    result = execute(:insert, connection, values.except('user_id'))
    return unless result

    raise 'Rust status insert returned an unexpected user' unless result.rows == [[@user_id]]

    witness(:insert)
    result
  end

  def self.update(connection, values, constraints)
    return unless constraints == { 'user_id' => @user_id } && connection.transaction_open?
    return if values.empty?

    count = execute(:update, connection, values)
    witness(:update) if count == 1
    count
  end

  def self.delete(connection, ids)
    return unless ids == @user_id

    count = execute(:delete, connection, {})
    witness(:delete) if count == 1
    count
  end

  def self.witness(operation)
    ActiveSupport::IsolatedExecutionState[OBSERVER_KEY]&.call(operation)
  end

  def self.execute(operation, connection, values)
    return unless (values.keys - COLUMNS).empty?

    bind_user = ActiveRecord::Relation::QueryAttribute.new('user_id', @user_id, UserStatus.type_for_attribute('user_id'))
    binds = [bind_user]
    mask = 0
    COLUMNS.each_with_index do |field, index|
      next unless values.key?(field)

      mask |= 1 << index
      binds << values.fetch(field)
    end
    query = nil
    callback = Fiddle::Closure::BlockCaller.new(Fiddle::TYPE_INT, [Fiddle::TYPE_VOIDP, Fiddle::TYPE_SIZE_T]) do |data, length|
      query = data[0, length]
      0
    end
    raise 'Rust refused a scoped status write' unless @writers.fetch(operation).call(mask, callback).zero? && query

    case operation
    when :insert then connection.exec_query(query, 'Rust UserStatus Create', binds)
    when :update then connection.exec_update(query, 'Rust UserStatus Update', binds)
    when :delete then connection.exec_delete(query, 'Rust UserStatus Delete', binds)
    end
  end

  module Service
    private

    def set_status
      return super unless ForgeCeProfileStatus.selected?(current_user, target_user)

      ForgeCeProfileStatus.with_scope(:set) { super }
    end

    def remove_status
      return super unless ForgeCeProfileStatus.selected?(current_user, target_user)

      ForgeCeProfileStatus.with_scope(:delete) { super }
    end
  end

  module Persistence
    def _insert_record(connection, values, returning)
      return super unless ActiveSupport::IsolatedExecutionState[SCOPE_KEY] == :set && !global_current_scope

      ForgeCeProfileStatus.insert(connection, values, returning) || super
    end

    def _update_record(values, constraints)
      return super unless ActiveSupport::IsolatedExecutionState[SCOPE_KEY] == :set &&
        !build_default_constraint && !global_current_scope

      with_connection { |connection| ForgeCeProfileStatus.update(connection, values, constraints) } || super
    end

    def delete(ids)
      return super unless ActiveSupport::IsolatedExecutionState[SCOPE_KEY] == :delete && !global_current_scope

      with_connection { |connection| ForgeCeProfileStatus.delete(connection, ids) } || super
    end
  end
end
