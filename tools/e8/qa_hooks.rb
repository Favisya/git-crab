# frozen_string_literal: true

require 'json'

RSpec.configure do |config|
  # Record the spec's own random name before the first POST. A failed example
  # may leave a project behind even when RSpec writes no result.
  config.before(:example) do |example|
    start = { id: example.id, full_description: example.full_description }
    start[:project] = project_name if example.metadata.fetch(:file_path).end_with?('/api/3_create/repository/files_spec.rb')
    File.open(ENV.fetch('E8_QA_STARTS'), 'a') { |file| file.puts(JSON.generate(start)) }
  end

  # Close each browser session after the spec's own key cleanup and before
  # Capybara resets its cookies. E8 must not carry these sessions into the swap.
  config.after(:example, file_path: %r{/repository/ssh_key_support_(create|delete)_spec\.rb\z}) do
    QA::Page::Main::Menu.perform(&:sign_out)
    raise 'QA did not return to sign-in' unless QA::Page::Main::Login.perform(&:can_sign_in?)
  end

  config.after(:example, file_path: %r{/3_create/snippet/}) do
    # The public share example signs out itself. A failed editor can leave
    # the session on a page without a working user menu.
    session = Capybara.current_session
    session.visit("#{QA::Runtime::Scenario.gitlab_address.to_s.delete_suffix('/')}/users/sign_in")
    unless session.current_path == '/users/sign_in'
      QA::Page::Main::Menu.perform do |menu|
        raise 'Missing QA user menu' unless menu.has_personal_area?

        menu.sign_out
      end
    end
    raise 'QA did not return to sign-in' unless QA::Page::Main::Login.perform(&:can_sign_in?)
  end
end
