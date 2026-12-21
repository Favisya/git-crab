#!/usr/bin/env bash
# Recover only the paired workload's registry project into the isolated CE instance.
set -euo pipefail
umask 077
source "${E8_REGISTRY_COMMON:-$(dirname "$0")/registry-conversion.sh}"
export E7_CE_CONTAINER=$CE_REVERSE_CONTAINER
registry_target ce "${E8_CE_REGISTRY_PORT:-18567}" "$CE_REVERSE_URL" "$FBASE/registries"
case "$1" in
    start) registry_start_restored; exit ;;
    stop) registry_stop; exit ;;
    verify) registry_verify "$CE_REVERSE_CREDS" "$(cat "$root/project")"; exit ;;
    import) ;;
    *) exit 2 ;;
esac
docker exec "$E7_CE_CONTAINER" cat /opt/gitlab/embedded/service/gitlab-rails/REVISION | grep -q '^1d622aeef06'
[[ $E7_LABEL =~ ^e7[a-f0-9]{8}$ ]]
psql -XAtq -v ON_ERROR_STOP=1 -v name="$E7_LABEL-registry" <<'SQL' |
SELECT json_build_object('uuid',pr.id,'path',pr.owner||'/'||pr.name,'visibility',pr.visibility,
    'images',(SELECT json_agg(json_build_object('id',r.id,'name',r.name,'created',r.created_at,
      'pending',r.cleanup_requested_at)) FROM container_registry_repositories r WHERE r.project_id=pr.id),
    'packages',(SELECT json_agg(json_build_object('id',p.id,'version',p.version,'creator',p.creator,
      'created',p.created_at,'downloaded',p.last_downloaded_at,'name',p.name,'type',p.package_type,
      'state',p.status,'pipeline',p.latest_pipeline_id,'files',(SELECT json_agg(json_build_object(
        'id',f.id,'path',f.path,'created',f.created_at,'sha',f.sha256,'payload',encode(f.data,'base64'),
        'pending',f.pending_delete_at,'pipeline',f.pipeline_id))
        FROM generic_package_files f WHERE f.package_id=p.id)) ORDER BY p.id)
      FROM generic_packages p WHERE p.project_id=pr.id))
  FROM projects pr WHERE pr.name=:'name' AND pr.ready;
SQL
jq -ces --slurpfile map "$MAP" '
    select(length==1) | .[0] |
    .target=$map[0].projects[.uuid] | .users=$map[0].users |
    select(.target.path==.path and (.target.id|type)=="number" and .visibility=="private"
      and (.images|length)==1 and .images[0].name=="" and .images[0].pending==null
      and (.packages|length)>0 and all(.packages[]; .name=="demo" and .type=="generic" and
      .state=="default" and .pipeline==null and (.version|test("^[0-9]+[.][0-9]+[.][0-9]+$")) and
      (.files|length)==1 and .files[0].path=="payload.bin" and .files[0].pending==null and .files[0].pipeline==null))
' > "$root/transfer.json"
jq -r '.packages[]|[.version,.files[0].sha]|@tsv' "$root/transfer.json" | LC_ALL=C sort > "$root/source.tsv"
cut -f1 "$root/source.tsv" > "$root/versions"
registry_stage "$CHECKPOINT/forge.tar" "$(jq -er .path "$root/transfer.json")" omnibus-gitlab-issuer
stage=$(docker exec -u git "$E7_CE_CONTAINER" mktemp /tmp/e8-registry.XXXXXXXX)
trap 'docker exec -u git "$E7_CE_CONTAINER" unlink "$stage"' EXIT
docker exec -i -u git "$E7_CE_CONTAINER" bash -c 'cat > "$1"' -- "$stage" < "$root/transfer.json"
docker exec -i -e "E8_TRANSFER=$stage" "$E7_CE_CONTAINER" gitlab-rails runner - \
    < "$(dirname "$0")/../ce/migration/reverse-registry.rb" > "$root/map.json"
jq -er '.project' "$root/map.json" > "$root/project"
cp "$root/source.tsv" "$root/files"
jq -c '{packages:(.packages|length),tags:(.packages|length),repository,repeated}' "$root/map.json"
