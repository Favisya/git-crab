# frozen_string_literal: true

# Run in the pinned CE so its uploader, sequence and local storage layout agree.
require "base64"
require "digest"
require "tmpdir"

source = JSON.parse(File.read(ENV.fetch("E8_TRANSFER")))
project = Project.find(source.fetch("target").fetch("id"))
raise "unexpected registry destination" unless project.private? && project.full_path == source.fetch("path")

rows = source.fetch("packages")
repo = source.fetch("images").sole
mapping = []
project.with_lock do
  packages = Packages::Package.where(project_id: project.id)
  repositories = ContainerRepository.where(project_id: project.id)
  fresh = packages.empty? && repositories.empty?
  attrs = { name: repo.fetch("name"), created_at: Time.iso8601(repo.fetch("created")) }
  repositories.create!(attrs) if fresh
  registry = repositories.sole
  raise "repository drift" unless registry.status.nil? && registry.name == attrs[:name] &&
    registry.created_at == attrs[:created_at]

  rows.each do |row|
    file = row.fetch("files").sole
    bytes = Base64.strict_decode64(file.fetch("payload").delete("\n"))
    digest = Digest::SHA256.hexdigest(bytes)
    raise "unexpected package content" unless bytes.bytesize == 65_536 && digest == file.fetch("sha")

    creator = User.find(source.fetch("users").fetch(row.fetch("creator")))
    raise "creator drift" unless creator.username == row.fetch("creator")

    identity = { project_id: project.id, package_type: :generic, name: row.fetch("name"),
                 version: row.fetch("version"), creator_id: creator.id, status: :default,
                 created_at: Time.iso8601(row.fetch("created")) }
    file_attrs = { project_id: project.id, file_name: file.fetch("path"), file_sha256: digest,
                   created_at: Time.iso8601(file.fetch("created")) }
    if fresh
      package = Packages::Generic::Package.create!(**identity, last_downloaded_at: row["downloaded"])
      Dir.mktmpdir do |dir|
        path = File.join(dir, "payload.bin")
        File.binwrite(path, bytes)
        File.open(path, "rb") { |io| package.package_files.create!(**file_attrs, file: io) }
      end
    end
    package = packages.where(identity).sole
    stored = package.package_files.sole
    raise "package file drift" unless stored.file_store == 1 && stored.default? &&
      stored.created_at == file_attrs[:created_at] && stored.file_name == file_attrs[:file_name] &&
      stored.file_sha256 == digest && stored.size == bytes.bytesize &&
      Digest::SHA256.file(stored.file.path).hexdigest == digest

    mapping << { source: row.fetch("id"), target: package.id, file: file.fetch("id"), target_file: stored.id }
  end
  raise "unexpected package count" unless packages.count == rows.size &&
    Packages::PackageFile.where(project_id: project.id).count == rows.size

  puts JSON.generate(project: project.id, repository: { source: repo.fetch("id"), target: registry.id },
    packages: mapping, repeated: !fresh)
end
