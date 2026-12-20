// A navigation can be retried before any button click. For a mutation,
// require a rejected document with no execution result.
class ValidationTimeout extends Error {}
class NavigationTimeout extends Error {}

async function navigate(page, url) {
    try {
        return await page.goto(url, { waitUntil: "domcontentloaded" });
    } catch (error) {
        if (error.name !== "TimeoutError") throw error;
        throw new NavigationTimeout("Issue navigation timed out", { cause: error });
    }
}

function checkValidation({ data, errors }) {
    if (data == null && Array.isArray(errors) && errors.length === 1
        && errors[0]?.message === "Timeout on validation of query" && !errors[0].path) {
        throw new ValidationTimeout("GraphQL validation timed out");
    }
}

// Keep only the phase and the HTTP status. A response body can contain
// private issue data. An unreadable body never proves a validation failure.
async function waitForIssueButton(button, latestResponse) {
    try {
        await button.waitFor();
    } catch (error) {
        if (error.name !== "TimeoutError") throw error;
        const response = latestResponse();
        error.issueButton = true;
        error.graphqlStatus = response?.status() ?? null;
        if (error.graphqlStatus === 200) {
            const body = await response.json().catch(() => null);
            if (body) checkValidation(body);
        }
        throw error;
    }
}

async function sample(op, action, recover, record = console.log) {
    const start = performance.now();
    try {
        await action();
    } catch (error) {
        const validation = error instanceof ValidationTimeout;
        const navigation = error instanceof NavigationTimeout
            && (op === "ui.issue.open" || op === "ui.issue.denied");
        const row = { op, ms: performance.now() - start, ok: false };
        if (validation || navigation || error?.name === "TimeoutError") row.timeout = true;
        if (validation) row.reason = "graphql_validation_timeout";
        if (navigation) row.reason = "navigation_timeout";
        if (error?.issueButton === true) {
            row.reason = "issue_button_timeout";
            row.graphql_status = error.graphqlStatus;
        }
        record(JSON.stringify(row));
        if (!(validation || navigation) || !recover) throw error;
        // The series has already failed. Recovery can only finish the fixture
        // for the exchange. Never emit a second sample or loop on another error.
        return recover(action);
    }
    record(JSON.stringify({ op, ms: performance.now() - start, ok: true }));
}

module.exports = { checkValidation, navigate, sample, ValidationTimeout, waitForIssueButton };
