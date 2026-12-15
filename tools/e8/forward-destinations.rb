# CE 19.6.2 uses attr_encrypted with per-attribute IVs and YAML webhook history.
require 'base64'
require 'json'
require 'openssl'
require 'yaml'

def decrypt(key, encoded, iv)
  bytes = Base64.decode64(encoded)
  cipher = OpenSSL::Cipher.new('aes-256-gcm').decrypt
  cipher.key = key
  cipher.iv = Base64.decode64(iv)
  cipher.auth_tag = bytes[-16, 16]
  cipher.auth_data = ''
  cipher.update(bytes[0...-16]) + cipher.final
end

dir = ARGV.fetch(0)
key = JSON.parse($stdin.read).fetch('gitlab_rails').fetch('db_key_base').byteslice(0, 32)
data = JSON.parse(File.read("#{dir}/destinations"))
webhook = data.fetch('webhook')
url = decrypt(key, webhook.delete('ciphertext'), webhook.delete('iv'))
abort 'Unexpected webhook destination' unless url == 'http://127.0.0.1:39623/issue'
%w[custom_headers url_variables].each do |field|
  value = JSON.parse(decrypt(key, webhook.delete(field), webhook.delete("#{field}_iv")))
  abort "Unexpected #{field}" unless [{}, []].include?(value)
  webhook[field] = []
end
webhook['url'] = url
File.write("#{dir}/hook", JSON.generate(webhook))
File.write("#{dir}/mapping", JSON.generate([{id: webhook.fetch('id'), source_url: url, target_url: url}]))
event = data.fetch('delivery')
abort 'Unacknowledged delivery' unless event.fetch('url') == url && event.fetch('response_status') == '200'
%w[request_headers request_data response_headers].each do |field|
  event[field] = YAML.safe_load(event.fetch(field))
end
abort 'Unexpected hook scope' unless event.dig('request_data', 'project', 'id') == webhook.fetch('project_id')
File.write("#{dir}/event", JSON.generate(event))

wiki = data.fetch('wiki')
properties = JSON.parse(decrypt(key, wiki.fetch('ciphertext'), wiki.fetch('iv')))
abort 'Unexpected integration destination' unless properties == {'external_wiki_url'=>'http://127.0.0.1:39623/help'}
File.write("#{dir}/integration", JSON.generate(properties))
