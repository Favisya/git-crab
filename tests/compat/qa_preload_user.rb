# Load the profile of the predefined test user before specs refer to it. The
# upstream CE strategy does this automatically for live environments, where
# the raw-email-patch example is excluded. Keep the original specs unchanged.
RSpec.configure do |config|
  config.before(:suite) do
    # Register after upstream's hooks so this runs before its user initialization.
    config.prepend_before(:example) do
      QA::Runtime::User::Store.initialize_user_api_client
    end
  end
end
