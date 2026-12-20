const assert = require("node:assert/strict");
const test = require("node:test");
const { checkValidation, navigate, sample, ValidationTimeout, waitForIssueButton } = require("./ui-sample.cjs");

const timeout = { message: "Timeout on validation of query" };
const fail = () => checkValidation({ errors: [timeout] });
const deadline = () => { throw Object.assign(new Error("deadline"), { name: "TimeoutError" }); };

test("one failed sample precedes recovery of a read-only navigation", async () => {
    for (const op of ["ui.issue.open", "ui.issue.denied"]) {
        const rows = [];
        let attempts = 0;
        const page = { goto() { if (++attempts === 1) deadline(); } };
        await sample(op, () => navigate(page, "/issue"), async action => {
            assert.equal(rows.length, 1);
            assert.equal(rows[0].ok, false);
            assert.equal(rows[0].reason, "navigation_timeout");
            assert.equal(rows[0].timeout, true);
            await action();
        }, row => rows.push(JSON.parse(row)));
        assert.equal(attempts, 2);
        assert.equal(rows.length, 1);
    }
});

test("a navigation may fail twice, other browser timeouts never trigger recovery", async () => {
    const read = () => navigate({ goto: deadline }, "/issue");
    const record = row => assert.equal(JSON.parse(row).ok, false);
    await assert.rejects(sample("ui.issue.open", read, action => action(), record), /navigation timed out/);
    for (const op of ["ui.issue.open", "ui.issue.denied", "ui.issue.close", "ui.issue.reopen"]) {
        const unexpected = () => assert.fail("unexpected recovery");
        await assert.rejects(sample(op, deadline, unexpected, record), /deadline/);
        if (op === "ui.issue.close" || op === "ui.issue.reopen") {
            await assert.rejects(sample(op, read, unexpected, record), /navigation timed out/);
        }
    }
});

test("a recovered fixture still has one failed timed operation", async () => {
    const rows = [];
    let attempts = 0;
    await sample("ui.issue.close", () => {
        if (++attempts === 1) fail();
    }, async action => {
        assert.equal(rows.length, 1);
        assert.equal(rows[0].ok, false);
        assert.equal(rows[0].timeout, true);
        await action();
    }, line => rows.push(JSON.parse(line)));
    assert.equal(rows.length, 1);
    assert.equal(attempts, 2);
});

test("ambiguous execution and other errors are never recovered", async () => {
    for (const response of [
        { data: {}, errors: [timeout] },
        { errors: [{ ...timeout, path: ["workItemUpdate"] }] },
        { errors: [timeout, { message: "denied" }] },
        { errors: [{ message: "denied" }] },
    ]) {
        let recovered = false;
        await assert.rejects(sample("ui.issue.reopen", () => {
            checkValidation(response);
            throw new Error("unexpected response");
        }, () => { recovered = true; }, row => assert.equal(JSON.parse(row).ok, false)), /unexpected response/);
        assert.equal(recovered, false);
    }
});

test("recovery stops on failed verification, a second timeout, or no exchange", async () => {
    const record = row => assert.equal(JSON.parse(row).ok, false);
    await assert.rejects(sample("ui.issue.open", fail, undefined, record), ValidationTimeout);
    await assert.rejects(sample("ui.issue.open", fail, action => action(), record), ValidationTimeout);
    await assert.rejects(sample("ui.issue.open", fail, () => { throw Error("state changed"); }, record), /state changed/);
});

test("missing issue control records the GraphQL status but never a response or retry", async () => {
    for (const status of [null, 403, 500, 200]) {
        const rows = [];
        const response = status && {
            status: () => status,
            json: async () => { throw Error("private response"); },
        };
        const open = () => waitForIssueButton({ waitFor: deadline }, () => response || undefined);
        await assert.rejects(sample("ui.issue.open", open, () => assert.fail("unexpected recovery"),
            line => rows.push(JSON.parse(line))), /deadline/);
        assert.equal(rows.length, 1);
        assert.deepEqual(rows[0], { op: "ui.issue.open", ms: rows[0].ms, ok: false,
            timeout: true, reason: "issue_button_timeout", graphql_status: status });
    }
});

test("only a proved validation timeout permits recovery after a button deadline", async () => {
    const response = { status: () => 200, json: async () => ({ errors: [timeout] }) };
    await assert.rejects(waitForIssueButton({ waitFor: deadline }, () => response), ValidationTimeout);
    await waitForIssueButton({ waitFor: async () => {} }, () => assert.fail("unexpected body read"));
});
