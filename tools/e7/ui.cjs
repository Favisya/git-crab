const assert = require("node:assert/strict");
const { readFileSync, writeFileSync } = require("node:fs");
const { createHash, X509Certificate } = require("node:crypto");
const { chromium } = require("playwright");
const { checkValidation, navigate, sample, waitForIssueButton } = require("./ui-sample.cjs");
const exchange = process.env.E8_PAIRED === "1" || process.env.E8_REPLAY === "1";

const { E7_BASE: base, E7_ROOT: root, E7_LABEL: label, E7_CREDS: credentials, E7_N } = process.env;
assert.match(base, /^https:\/\/127\.0\.0\.1:\d+$/);
assert.match(label, /^e7[a-f0-9]{8}$/);
const { owner, outsider } = JSON.parse(readFileSync(credentials));
const name = label + "-ui";
const file = root + "/ui.json";
const title = "E7 work item " + label;
const description = "Review **release**";
const path = owner.username + "/" + name;

async function rest(method, endpoint, data, status = 200, actor = owner) {
    const response = await fetch(base + "/api/v4" + endpoint, {
        method, redirect: "error", body: JSON.stringify(data),
        headers: { "PRIVATE-TOKEN": actor.token, "Content-Type": "application/json" },
    });
    assert.equal(response.status, status, method + " " + endpoint + " HTTP " + response.status);
    if ([200, 201].includes(status)) return response.json();
}

async function login(browser, actor) {
    const page = await browser.newPage({
        locale: "en-US", serviceWorkers: "block", viewport: { width: 1450, height: 940 },
    });
    // Limit requests to this stack. Playwright routing also disables the HTTP cache.
    await page.route("**/*", route => route.request().url().startsWith(base + "/") ? route.continue() : route.abort());
    await page.goto(base + "/users/sign_in", { waitUntil: "domcontentloaded" });
    await page.locator('[name="user[login]"]').fill(actor.username);
    const password = page.locator('[name="user[password]"]');
    await password.fill(actor.password);
    await password.press("Enter");
    await page.waitForURL(url => url.pathname !== "/users/sign_in", { waitUntil: "domcontentloaded" });
    return page;
}

async function toggle(page, button, next) {
    const [response] = await Promise.all([
        page.waitForResponse(r => r.url() === base + "/api/graphql" && r.request().method() === "POST"
            && r.request().postDataJSON().operationName === "workItemUpdate"),
        button.click(),
    ]);
    assert.equal(response.status(), 200);
    const { data, errors } = await response.json();
    checkValidation({ data, errors });
    assert.ok(!errors?.length, "workItemUpdate returned GraphQL errors");
    assert.deepEqual(data.workItemUpdate.errors, []);
    assert.equal(data.workItemUpdate.workItem.title, title);
    await next.waitFor();
}

async function stateEvents(api, expected) {
    assert.ok(Number.isSafeInteger(expected) && expected >= 0);
    const times = [];
    for (let page = 1; times.length <= expected; ++page) {
        const events = await rest("GET", api + "/resource_state_events?per_page=100&page=" + page);
        for (const event of events) {
            assert.equal(event.user.username, owner.username);
            assert.equal(event.state, times.length % 2 === 0 ? "closed" : "reopened");
            times.push(event.created_at);
        }
        if (events.length < 100) break;
    }
    assert.equal(times.length, expected);
    return times;
}

async function run(issueURL, api, capture, cycles) {
    const cert = new X509Certificate(readFileSync(process.env.E7_CA));
    const key = cert.publicKey.export({ type: "spki", format: "der" });
    const pin = createHash("sha256").update(key).digest("base64");
    const browser = await chromium.launch({
        executablePath: process.env.CHROMIUM || "/usr/bin/chromium",
        args: ["--ignore-certificate-errors-spki-list=" + pin],
    });
    try {
        const denied = capture ? null : await login(browser, outsider);
        const page = await login(browser, owner);
        // The first CE visit may load the work item view on a clean install.
        // Keep the measured navigations and actions on Playwright's default deadline.
        if (process.env.E7_WARMUP === "1") page.setDefaultTimeout(90000);
        const close = page.getByRole("button", { name: "Close issue", exact: true });
        const reopen = page.getByRole("button", { name: "Reopen issue", exact: true });
        async function openIssue(button = close) {
            let query;
            function observe(response) {
                if (response.url() === base + "/api/graphql"
                    && response.request().method() === "POST"
                    && response.request().postDataJSON()?.operationName === "namespaceWorkItem") query = response;
            }
            page.on("response", observe);
            try {
                const response = await navigate(page, issueURL);
                assert.equal(response.status(), 200);
                await waitForIssueButton(button, () => query);
            } finally {
                page.off("response", observe);
            }
            assert.equal((await page.getByTestId("work-item-title").innerText()).trim(), title);
            await page.getByTestId("work-item-description-wrapper").locator("strong")
                .filter({ hasText: /^release$/ }).waitFor();
            // Include the initial activity and sidebar requests in the timed
            // navigation before starting a mutation against the same page.
            if (exchange && !capture) await page.waitForLoadState("networkidle");
        }
        if (capture) {
            const openedAt = Date.now();
            await openIssue();
            // CE fills the Activity timeline after the title and description.
            await page.getByText(/^reopened\b/i).first().waitFor();
            const { captureWorkItem } = require("../e8/compare-ui.cjs");
            console.log(JSON.stringify(await captureWorkItem(page, root, { ...capture, openedAt })));
            return;
        }
        for (let i = 0; i < Number(E7_N); ++i) {
            const recover = (closed, reload) => exchange ? async action => {
                const issue = await rest("GET", api);
                assert.equal(issue.title, title);
                assert.equal(issue.description, description);
                assert.equal(issue.state, closed ? "closed" : "opened");
                await stateEvents(api, 2 * (cycles + i) + Number(closed));
                await rest("GET", api, undefined, 404, outsider);
                if (reload) await openIssue(closed ? reopen : close);
                await action();
            } : undefined;
            await sample("ui.issue.denied", async () => {
                const response = await navigate(denied, issueURL);
                assert.equal(response.status(), 404);
                assert.ok(!(await denied.locator("body").innerText()).includes(title));
            }, recover(false, false));
            await sample("ui.issue.open", openIssue, recover(false, false));
            await sample("ui.issue.close", () => toggle(page, close, reopen), recover(false, true));
            const closed = await rest("GET", api);
            assert.equal(closed.state, "closed");
            assert.ok(closed.closed_at && closed.closed_by.username === owner.username);
            await sample("ui.issue.reopen", () => toggle(page, reopen, close), recover(true, true));
            const reopened = await rest("GET", api);
            assert.equal(reopened.state, "opened");
            assert.equal(reopened.closed_at, null);
            assert.equal(reopened.closed_by, null);
        }
    } finally {
        await browser.close();
    }
}

async function main(mode) {
    if (mode === "prepare") {
        const project = await rest("POST", "/projects", { name, visibility: "private" }, 201);
        assert.equal(project.path_with_namespace, path);
        writeFileSync(file, JSON.stringify({ id: project.id }));
        const issue = await rest("POST", "/projects/" + project.id + "/issues", { title, description }, 201);
        writeFileSync(file, JSON.stringify({ id: project.id, iid: issue.iid, cycles: 0 }));
        return;
    }
    const { id, iid, cycles } = JSON.parse(readFileSync(file));
    const project = "/projects/" + id;
    const metadata = await rest("GET", project);
    assert.equal(metadata.path_with_namespace, path);
    assert.equal(metadata.visibility, "private");
    const api = project + "/issues/" + iid;
    if (mode === "cleanup") {
        if (process.env.E8_REPLAY !== "1") await rest("DELETE", project, undefined, 202);
    } else if (mode === "capture") {
        const issue = await rest("GET", api);
        const events = await stateEvents(api, 2 * cycles);
        await run(base + "/" + path + "/-/work_items/" + iid, api,
            { name, id, created: issue.created_at, events });
    } else if (mode === "run") {
        assert.match(E7_N, /^[1-9]\d*$/);
        await run(base + "/" + path + "/-/work_items/" + iid, api, null, cycles);
        writeFileSync(file, JSON.stringify({ id, iid, cycles: cycles + Number(E7_N) }));
    } else if (mode === "verify") {
        await rest("GET", api, undefined, 404, outsider);
        const issue = await rest("GET", api);
        assert.equal(issue.title, title);
        assert.equal(issue.description, description);
        assert.equal(issue.state, "opened");
        assert.ok(cycles > 0);
        await stateEvents(api, 2 * cycles);
        console.log(JSON.stringify({ title, description, state: issue.state, outsider: 404 }));
    } else {
        throw Error("unknown mode");
    }
}
main(process.argv[2]).catch(e => {
    // Playwright's full call log can include form input.
    console.error(e.name, e.message.split("\n")[0], e.stack.split("\n").find(line => line.includes("ui.cjs:")));
    process.exitCode = 1;
});
