#!/usr/bin/env bash
# Both event checks listen on loopback in the sender’s own network namespace.
receiver() {
    if [[ $E7_SIDE == ce ]]; then
        docker exec -u git "$E7_CE_CONTAINER" timeout 45 /opt/gitlab/embedded/bin/ruby -rwebrick -e '
            STDOUT.sync = true
            server = WEBrick::HTTPServer.new(BindAddress:"127.0.0.1",Port:39623,AccessLog:[])
            server.mount_proc("/issue") do |request, response|
                unless request.request_method == "POST" && request.path == "/issue"
                    response.status = 405
                    next
                end
                response.body = "OK"
                puts request.body
                server.shutdown
            end
            puts "ready"
            server.start'
    else
        timeout 45 node -e '
            const server = require("node:http").createServer((req, res) => {
                if (req.method !== "POST" || req.url !== "/issue") return res.writeHead(404).end();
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
