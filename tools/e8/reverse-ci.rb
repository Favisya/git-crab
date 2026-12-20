# frozen_string_literal: true

# Run in the pinned CE via gitlab-rails runner. Only the completed, two-stage
# benchmark pipelines are supported. Never trigger a pipeline or a job callback.
require "base64"
require "digest"
require "open3"
require "tmpdir"

def payload(encoded, digest)
  bytes = Base64.strict_decode64(encoded.delete("\n"))
  raise "missing or changed CI bytes" if bytes.empty? || Digest::SHA256.hexdigest(bytes) != digest

  bytes
end

def artifact(job, type, path, created, expires = nil)
  size = File.size(path)
  digest = Digest::SHA256.file(path).hexdigest
  args = { partition_id: job.partition_id, project_id: job.project_id, job_id: job.id, file_type: type }
  if @fresh
    format = { archive: :zip, metadata: :gzip, trace: nil }.fetch(type)
    File.open(path, "rb") do |file|
      saved = Ci::JobArtifact.create!(**args, file: file, file_format: format, file_sha256: digest,
        created_at: created, expire_at: expires, locked: job.pipeline.locked, accessibility: :public)
      saved.store_file_now! if saved.file.cached?
    end
  end
  stored = Ci::JobArtifact.find_by!(args)
  unless stored.stored? && stored.local_store? && stored.size == size &&
      Digest::SHA256.file(stored.file.path).hexdigest == digest && stored.expire_at == expires
    raise "artifact mismatch for job #{job.id}, #{type} local=#{stored.local_store?} stored=#{stored.stored?} size=#{stored.size}/#{size}"
  end
  stored
end

def files(job, row)
  Dir.mktmpdir do |dir|
    log = File.join(dir, "job.log")
    File.binwrite(log, payload(row.fetch("trace"), row.fetch("trace_digest")))
    artifact(job, :trace, log, job.finished_at)
    return unless (archive = row.fetch("archive"))

    zip = File.join(dir, "artifacts.zip")
    File.binwrite(zip, payload(archive.fetch("data"), archive.fetch("digest")))
    metadata, result = Open3.capture2("/opt/gitlab/embedded/bin/gitlab-zip-metadata", zip)
    raise "cannot derive archive metadata" unless result.success? && !metadata.empty?

    index = File.join(dir, "metadata.gz")
    File.binwrite(index, metadata)
    expires = archive["expires_at"] && Time.iso8601(archive["expires_at"])
    artifact(job, :archive, zip, archive.fetch("created_at"), expires)
    artifact(job, :metadata, index, archive.fetch("created_at"), expires)
  end
end

def import_job(pipeline, row)
  scope = { project_id: pipeline.project_id, partition_id: pipeline.partition_id }
  keys = scope.merge(id: row.fetch("id"), commit_id: pipeline.id)
  raise "job was not successful" unless row["status"] == "success" && row["when"] == "on_success"

  options = { script: row.fetch("script") }
  options[:artifacts] = { paths: row.fetch("paths") } if row["archive"]
  config = { options: options, yaml_variables: [], tag_list: row.fetch("tags") }
  definition = Ci::JobDefinition.fabricate(**scope, config: config)
  if @fresh
    stage_id = Ci::Stage.insert!({ **scope, pipeline_id: pipeline.id, status: :success,
      position: row.fetch("index"), name: row.fetch("stage"),
      created_at: row.fetch("created_at"), updated_at: row.fetch("finished_at") }, returning: [:id]).rows.sole.sole
    Ci::Build.insert!({ **keys.except(:id), type: "Ci::Build", name: row.fetch("name"), stage_idx: row["index"],
      user_id: pipeline.user_id, status: "success", stage_id: stage_id, ref: pipeline.ref,
      tag: false, protected: pipeline.protected, when: "on_success", retried: false,
      allow_failure: false, processed: true, scheduling_type: :stage, created_at: row["created_at"],
      updated_at: row["finished_at"], started_at: row.fetch("started_at"), queued_at: row.fetch("queued_at"),
      finished_at: row["finished_at"], artifacts_expire_at: row.dig("archive", "expires_at") })
    Ci::BuildSource.insert!({ **scope, build_id: keys[:id], source: pipeline.source })
    Ci::BuildName.insert!({ **scope, build_id: keys[:id], name: row["name"] })
    saved = Ci::JobDefinition.find_by(**scope, checksum: definition.checksum) || definition.tap(&:save!)
    Ci::JobDefinitionInstance.insert!({ **scope, job_id: keys[:id], job_definition_id: saved.id })
  end
  job = Ci::Build.find_by!(keys)
  unless job.name == row["name"] && job.status == "success" && job.user_id == pipeline.user_id &&
      job.stage == row["stage"] && job.job_definition.checksum == definition.checksum
    raise "job #{job.id} differs from source"
  end
  files(job, row)
end

def import_pipeline(project, user, pipeline, latest)
  id = pipeline.fetch("id")
  jobs = pipeline.fetch("builds")
  branch = pipeline.fetch("ref")
  api = pipeline["source"] == "api" && branch == "main"
  push = pipeline["source"] == "push" && pipeline["iid"] == 2 && branch == "e8-proof-a"
  unless (api || push) && pipeline["status"] == "success" && !pipeline["tag"] &&
      pipeline["sha"] == project.commit(branch)&.id && pipeline["sha"] == project.commit("main")&.id &&
      jobs.map { |j| j.fetch("name") } == %w[producer consumer] && !jobs.last["archive"] &&
      jobs.first.fetch("archive").values_at("type", "filename") == %w[archive artifacts.zip]
    raise "unsupported CI history for pipeline #{id}"
  end

  scope = { partition_id: Ci::Pipeline.current_partition_value, project_id: project.id, id: id }
  if @fresh
    ref = Ci::Ref.find_or_create_by!(project_id: project.id, ref_path: "refs/heads/#{branch}").tap { |r| r.succeed! if r.unknown? }
    started = Time.iso8601(jobs.first.fetch("started_at"))
    finished = Time.iso8601(jobs.last.fetch("finished_at"))
    Ci::Pipeline.insert!({ **scope.except(:id), iid: pipeline.fetch("iid"), user_id: user.id, status: "success",
      ref: pipeline["ref"], sha: pipeline["sha"], tag: false, protected: pipeline.fetch("protected"),
      before_sha: pipeline["before_sha"] || Gitlab::Git::SHA1_BLANK_SHA, source: pipeline["source"],
      config_source: :repository_source, ci_ref_id: ref.id, created_at: pipeline.fetch("created_at"),
      updated_at: pipeline.fetch("updated_at"), started_at: started, finished_at: finished,
      duration: (finished - started).round, locked: latest && pipeline["keep_latest"] ? :artifacts_locked : :unlocked })
  end
  saved = Ci::Pipeline.find_by!(scope)
  unless saved.iid == pipeline["iid"] && saved.user_id == user.id && saved.status == "success" &&
      saved.sha == pipeline["sha"] && saved.ref == pipeline["ref"] && saved.source == pipeline["source"]
    raise "pipeline #{id} differs from source"
  end
  jobs.sort_by { |j| j.fetch("id") }.each { |row| import_job(saved, row) }
end

# insert! bypasses AtomicInternalId. An existing zero counter makes CE try IID
# 1, then retry with an empty stage list after the uniqueness violation. Use
# the same tracker as CE project imports and exercise the real allocator
# without consuming an IID or saving a pipeline.
def reconcile_pipeline_iid(project, last_iid)
  InternalId.transaction do
    Ci::Pipeline.track_project_iid!(project, last_iid)
    InternalId.transaction(requires_new: true) do
      generated = Ci::Pipeline.new(project: project).ensure_project_iid!
      raise "wrong next pipeline IID" unless generated == last_iid + 1

      raise ActiveRecord::Rollback
    end
    counter = InternalId.find_by!(project_id: project.id, usage: :ci_pipelines)
    raise "pipeline IID probe changed the counter" unless counter.last_value == last_iid
  end
end

source = JSON.parse(File.read(ENV.fetch("E8_CI_FILE")))
rows = source.fetch("history")
uuid = rows.map { |p| p.fetch("project") }.uniq.sole
actor = rows.map { |p| p.fetch("actor") }.uniq.sole
target = source.fetch("map").fetch("projects").fetch(uuid)
project = Project.find(target.fetch("id"))
user = User.find(source.fetch("map").fetch("users").fetch(actor))
unless project.full_path == target["path"] && project.private? && user.username == actor &&
    rows.all? { |p| p["path"] == project.full_path } && project.namespace.owner_id == user.id
  raise "unexpected CI destination"
end

Ci::ApplicationRecord.transaction do
  # CE assigns all primary keys by trigger. Rewind only empty synthetic
  # histories, under an exclusive lock, with transactional sequence changes.
  connection = Ci::Pipeline.connection
  connection.execute("LOCK TABLE p_ci_pipelines, p_ci_builds IN SHARE ROW EXCLUSIVE MODE")
  @fresh = !Ci::Pipeline.exists?
  if @fresh
    raise "orphan CI jobs" if Ci::Build.exists? || Ci::JobArtifact.exists?
    connection.execute("ALTER SEQUENCE ci_pipelines_id_seq RESTART WITH 1")
    connection.execute("ALTER SEQUENCE ci_builds_id_seq RESTART WITH 1")
  end
  latest = rows.group_by { |row| row.fetch("ref") }.transform_values(&:last)
  rows.each { |row| import_pipeline(project, user, row, row == latest.fetch(row["ref"])) }
  expected = [rows.length, rows.length * 2, rows.length * 4]
  actual = [Ci::Pipeline.count, Ci::Build.count, Ci::JobArtifact.count]
  raise "CI object count mismatch" unless actual == expected
end
last_iid = rows.map { |row| row.fetch("iid") }.max
reconcile_pipeline_iid(project, last_iid)
puts JSON.generate(version: 1, project: project.id, next_iid: last_iid + 1, pipelines: rows.length, jobs: source.fetch("jobs"),
  traces: source["jobs"], archives: source["archives"], metadata: source["archives"], ids_preserved: true,
  first: rows.first["id"], last: rows.last["id"], retried: !@fresh)
