# frozen_string_literal: true

# gitlab-rails runner on the isolated CE 19.6.2 destination. Only inline,
# same-project histories with a single restored review are supported.
require "json"
require "time"

def prepare_version(mr, row, commits)
  base, start, head = row.values_at("base_commit_sha", "start_commit_sha", "head_commit_sha")
  project = mr.target_project
  unless [base, start, head].all? { |sha| /\A[0-9a-f]{40}\z/.match?(sha) } &&
      project.merge_base_commit(head, start)&.sha == base
    raise "invalid merge base for version #{row['id']}"
  end

  at = Time.iso8601(row.fetch("created_at"))
  patch = project.repository.get_patch_id(base, head, whole_diff_hash: true)
  diff = MergeRequestDiff.new(id: row.fetch("id"), merge_request: mr, project_id: project.id,
    diff_type: :regular, importing: true, base_commit_sha: base, start_commit_sha: start,
    head_commit_sha: head, patch_id_sha: patch, created_at: at, updated_at: at)
  # Resolve the original start and head in Gitaly, never the current tips.
  diff.preload_gitaly_data
  files = diff.send(:merge_request_diff_file_rows).map { |f| f.except(:merge_request_diff_id).stringify_keys }
  unless patch.present? && files.any? && files.none? { |f| f["too_large"] } &&
      commits.first == head && diff.compare.commits.reverse.map(&:id) == commits
    raise "Git content differs for version #{diff.id}"
  end
  { diff: diff, files: files, commits: commits }
end

def verify_version!(record, diff:, files:, commits:)
  actual = record.merge_request_diff_files.to_a
  unless record.regular? && record.collected? && !record.stored_externally? &&
      record.project_id == diff.project_id && record.merge_request_id == diff.merge_request_id &&
      record.diff_refs == diff.diff_refs && record.patch_id_sha == diff.patch_id_sha &&
      record.commits_count == commits.size && record.commit_shas(mode: :force_metadata) == commits &&
      record.real_size == files.size.to_s && record.files_count == files.size && actual.size == files.size &&
      files.zip(actual).all? { |expected, saved| saved.attributes.slice(*expected.keys) == expected }
    raise "CE version #{record.id} differs from Git"
  end
end

# A fresh CE assigns its own IDs to the latest diff and sometimes a hidden
# merge head. Move just those rows. Deleting a parent queues asynchronous
# deletion of its commits, which could later erase a restored version.
def move_version!(diff, id)
  return if diff.id == id

  raise "unexpected CE destination" if diff.stored_externally? || MergeRequestDiff.exists?(id: id)
  children = [MergeRequestDiffFile, MergeRequestDiffCommit].map do |model|
    scope = model.where(merge_request_diff_id: diff.id)
    rows = scope.order(:relative_order).map(&:attributes)
    if rows.empty? || rows.any? { |r| r["project_id"] != diff.project_id } || model.exists?(merge_request_diff_id: id)
      raise "unexpected diff children"
    end
    raise "diff children changed" unless scope.delete_all == rows.size
    [model, rows.each { |r| r["merge_request_diff_id"] = id }]
  end
  scope = MergeRequestDiff.where(id: diff.id, merge_request_id: diff.merge_request_id,
    project_id: diff.project_id, diff_type: diff.diff_type)
  raise "diff moved concurrently" unless scope.update_all(id: id) == 1
  children.each do |model, rows|
    model.insert_all!(rows, returning: false)
    unless model.where(merge_request_diff_id: id).order(:relative_order).map(&:attributes) == rows
      raise "diff children changed while moving #{diff.id}"
    end
  end
end

source = JSON.parse(ENV.fetch("E8_VERSIONS"))
rows = source.fetch("versions")
ids = rows.map { |r| r.fetch("id") }
unless Gitlab::VERSION == "19.6.2" && Gitlab.revision == "1d622aeef06" && !Gitlab.config.external_diffs.enabled &&
    rows.size >= 2 && rows.size == source.fetch("commits").size &&
    ids.all? { |id| id.is_a?(Integer) && id.positive? } && ids == ids.sort.uniq &&
    rows.all? { |r| r.fetch("review_id") == source.fetch("source") }
  raise "unexpected source history or unsupported CE release"
end

mr = MergeRequest.find_by!(id: source.fetch("target"), iid: source.fetch("iid"),
  source_project_id: source.fetch("project_id"), target_project_id: source.fetch("project_id"),
  source_branch: source.fetch("source_branch"), target_branch: source.fetch("target_branch"))
raise "unexpected review" unless mr.opened? && mr.target_project.private? && mr.target_project.full_path == source.fetch("path")

history = Gitlab::GitalyClient.allow_n_plus_1_calls do
  rows.zip(source["commits"]).map { |row, commits| prepare_version(mr, row, commits) }
end
dates = history.map { |item| item[:diff].created_at }
raise "unordered version timestamps" unless dates == dates.sort

retried = MergeRequestDiff.transaction do
  db = MergeRequestDiff.connection
  db.execute("LOCK TABLE merge_request_diffs IN SHARE ROW EXCLUSIVE MODE")
  mr.lock!
  visible = MergeRequestDiff.regular.where(merge_request_id: mr.id).order(:id)
  existing = visible.to_a
  raise "missing or stale latest version" unless existing.any? && existing.last.id == mr.latest_merge_request_diff_id
  raise "foreign version ID" if MergeRequestDiff.where(id: ids).where.not(merge_request_id: mr.id).exists?
  next_id = db.select_value("SELECT last_value + is_called::int FROM merge_request_diffs_id_seq")
  fresh = existing.one?
  if fresh
    latest = history.last.fetch(:diff)
    verify_version!(existing.last, **history.last)
    hidden = MergeRequestDiff.merge_head.find_by(merge_request_id: mr.id)
    if hidden && ids.include?(hidden.id)
      raise "foreign merge head" unless hidden.project_id == mr.target_project_id
      hidden_id = [ids.last + 1, next_id, MergeRequestDiff.maximum(:id) + 1].max
    end
    affected = (ids + [existing.last.id, hidden_id]).compact.uniq
    raise "foreign latest pointer" if MergeRequest.where(latest_merge_request_diff_id: affected).where.not(id: mr.id).exists?
    # Archived, replicated or queued-for-deletion data cannot safely reuse IDs.
    unsafe = db.select_value(<<~SQL)
      SELECT EXISTS (SELECT FROM merge_request_diff_details WHERE merge_request_diff_id IN (#{affected.join(',')}))
        OR EXISTS (SELECT FROM merge_request_diff_files_archived WHERE merge_request_diff_id IN (#{affected.join(',')}))
        OR EXISTS (SELECT FROM loose_foreign_keys_deleted_records WHERE fully_qualified_table_name='public.merge_request_diffs'
                   AND primary_key_value IN (#{affected.join(',')}))
    SQL
    raise "unsupported diff references" if unsafe

    move_version!(hidden, hidden_id) if hidden_id
    mr.update_columns(latest_merge_request_diff_id: nil)
    move_version!(existing.last, latest.id)
    MergeRequestDiff.find(latest.id).update_columns(created_at: latest.created_at, updated_at: latest.created_at)
    history[0...-1].each do |item|
      diff = item.fetch(:diff)
      # Import mode suppresses public events, latest-pointer changes and jobs.
      diff.save!
      diff.save_git_content
      diff.update_columns(updated_at: diff.created_at)
    end
    mr.update_columns(latest_merge_request_diff_id: latest.id)
    high = MergeRequestDiff.maximum(:id)
    db.execute("ALTER SEQUENCE merge_request_diffs_id_seq RESTART WITH #{high + 1}") if next_id <= high
  end

  saved = visible.reload.to_a
  unless saved.map(&:id) == ids && saved.map(&:created_at) == dates && mr.reload.latest_merge_request_diff_id == ids.last
    raise "CE version IDs, timestamps or latest pointer differ"
  end
  saved.zip(history).each { |record, item| verify_version!(record, **item) }
  !fresh
end
puts JSON.generate(review: mr.id, versions: ids, retried: retried)
