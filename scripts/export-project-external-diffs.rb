# Run inside a GitLab CE 19.6.2 snapshot for one project.
require 'digest'
require 'json'
require 'tempfile'

abort 'Expected GitLab CE 19.6.2' unless Gitlab::VERSION == '19.6.2' && !Gitlab.ee?

project_id = Integer(ENV.fetch('FORGE_SOURCE_PROJECT_ID'))
directory = ENV.fetch('FORGE_EXTERNAL_DIFF_DIR')
limit = 8 * 1024 * 1024
Dir.mkdir(directory, 0o700)

Tempfile.create(['external-diffs', '.ndjson'], directory) do |manifest|
  MergeRequestDiff.transaction(isolation: :repeatable_read) do
    MergeRequestDiff.connection.execute('SET TRANSACTION READ ONLY')
    Project.find(project_id)
    MergeRequestDiff.where(project_id: project_id, stored_externally: true).find_each do |version|
      bytes = version.external_diff.open { |file| file.binmode.read(limit + 1) }
      abort "External diff #{version.id} exceeds 8 MiB" if bytes.bytesize > limit

      detail = JSON.parse(API::Entities::MergeRequestDiffFull.represent(version).to_json)
      files = version.merge_request_diff_files.order(:relative_order).to_a
      diffs = detail.fetch('diffs')
      abort "File metadata differs for external diff #{version.id}" unless files.size == diffs.size

      slices = files.zip(diffs).map do |file, diff|
        unless file.old_path == diff.fetch('old_path') && file.new_path == diff.fetch('new_path')
          abort "File order differs for external diff #{version.id}"
        end
        diff.except('diff').merge(offset: file.external_diff_offset, size: file.external_diff_size,
          binary: file.binary?)
      end
      blob_name = "external-diff-#{version.id}.bin"
      File.open(File.join(directory, blob_name), 'wb', 0o600) { |file| file.write(bytes) }
      row = detail.slice('created_at', 'base_commit_sha', 'start_commit_sha', 'head_commit_sha').merge(
        source_project: project_id, source_review: version.merge_request_id, version_id: version.id,
        blob: blob_name, sha256: Digest::SHA256.hexdigest(bytes), size: bytes.bytesize,
        metadata: detail.slice('state', 'patch_id_sha', 'real_size', 'commits').merge(files: slices))
      manifest.puts(JSON.generate(row))
    end
  end
  manifest.flush
  File.rename(manifest.path, File.join(directory, 'external-diffs.ndjson'))
end
