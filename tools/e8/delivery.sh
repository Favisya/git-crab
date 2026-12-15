#!/usr/bin/env bash
# Receive an actual issue event on each application's loopback listener.
set -euo pipefail
source tools/e8/exchange.sh
witness=$E7_ROOT/statuses
project=$(<"$E7_ROOT/git/id")
title=$E7_LABEL-delivery
if [[ ${E8_REPLAY:-} == 1 ]]; then
    title+=-b
    # Avoid delivering the second event to both the inherited and the new hook.
    id=$(<"$E7_ROOT/inherited-hook")
    [[ $id =~ ^[1-9][0-9]*$ ]]
    witness= e8_api 204 owner DELETE "$project/hooks/$id"
fi
receiver() {
    if [[ $E7_SIDE == ce ]]; then
        docker exec -u git "$E7_CE_CONTAINER" timeout 45 /opt/gitlab/embedded/bin/ruby -rwebrick -e '
            STDOUT.sync = true
            server = WEBrick::HTTPServer.new(BindAddress:"127.0.0.1",Port:39623,AccessLog:[])
            server.mount_proc("/issue") do |request, response|
                response.body = "OK"
                puts request.body
                server.shutdown
            end
            puts "ready"
            server.start'
    else
        timeout 45 node -e '
            const server = require("node:http").createServer((req, res) => {
                if (req.url !== "/issue") return res.writeHead(404).end();
                let data = "";
                req.on("data", chunk => data += chunk).on("end", () => {
                    console.log(data);
                    res.end("OK");
                    server.close();
                });
            });
            server.listen(39623,"127.0.0.1", () => console.log("ready"))'
    fi
}
receiver > "$E7_ROOT/receipt" 2> "$E7_ROOT/sink.log" &
listener=$!
for _ in {1..100}; do
    kill -0 "$listener"
    if grep -q '^ready$' "$E7_ROOT/receipt"; then break; fi
    sleep 0.1
done
grep -q '^ready$' "$E7_ROOT/receipt"
e8_api 201 owner POST "$project/hooks" --json '{"url":"http://127.0.0.1:39623/issue","issues_events":true,"push_events":false}'
id=$(jq -er '.id' "$E7_ROOT/response")
e8_api 201 developer POST "$project/issues" --json "{\"title\":\"$title\"}"
iid=$(jq -er '.iid' "$E7_ROOT/response")
wait "$listener"
tail -n +2 "$E7_ROOT/receipt" | jq -se --arg title "$title" --argjson project "$project" --argjson iid "$iid" \
    'length==1 and .[0].project.id==$project and (.[0].object_attributes |
     .action=="open" and .title==$title and .iid==$iid)'
# The sender commits the event history after the receiver acknowledges the request.
for _ in {1..60}; do
    witness=$E7_ROOT/poll
    e8_api 200 owner GET "$project/hooks/$id/events"
    if jq -e 'length>0' "$E7_ROOT/response" >/dev/null; then break; fi
    sleep 0.25
done
jq -e --argjson iid "$iid" 'length==1 and .[0].response_status=="200" and .[0].request_data.object_attributes.iid==$iid' "$E7_ROOT/response"
tail -1 "$E7_ROOT/poll" >> "$E7_ROOT/statuses"
