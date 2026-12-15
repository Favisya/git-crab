// The raw RGBA comparison is authoritative. Re-render a diagnostic copy only
// after saving that image, without hiding any part of the page.
const assert = require("node:assert/strict");
const { createHash } = require("node:crypto");
const { existsSync, readFileSync, writeFileSync } = require("node:fs");
const { PNG } = require("pngjs");

function pixels(bytes) {
    const { width, height, data } = PNG.sync.read(bytes);
    assert.equal(width, 1450);
    assert.equal(height, 940);
    return { data, hash: createHash("sha256").update(data).digest("hex") };
}

// Runs in Chromium after the raw capture. Only change a time label if its
// timestamp, displayed age and (for timeline rows) action agree with the API.
function diagnose({ name, id, created, events, openedAt }) {
    const now = Date.now();
    const relative = new Intl.RelativeTimeFormat("en-US");
    function age(ms) {
        if (ms < 10000) return "just now";
        for (const [unit, scale] of [["day", 86400], ["hour", 3600], ["minute", 60], ["second", 1]]) {
            if (ms >= scale * 1000) return relative.format(-Math.floor(ms / (scale * 1000)), unit);
        }
    }
    function normalize(time, expected) {
        const date = Date.parse(expected);
        if (!time || time.childElementCount || !Number.isFinite(date) || date > now ||
            Math.floor(Date.parse(time.dateTime) / 1000) !== Math.floor(date / 1000)) return false;
        const text = time.textContent.trim();
        if (text !== age(now - date) && text !== age(openedAt - date)) return false;
        time.textContent = "1 minute ago";
        return true;
    }
    const header = document.querySelector('[data-testid="work-item-created"]');
    const imported = header ? [...header.parentElement.querySelectorAll(".gl-badge")]
        .some(el => el.offsetWidth && el.innerText.trim() === "Imported") : null;
    const sections = [...document.querySelectorAll('[data-testid="menu-section-button"]')]
        .filter(el => el.offsetWidth).map(el => el.dataset.qaSectionName);
    const link = [...document.links].find(el => el.offsetWidth && el.pathname.endsWith("/" + name)
        && el.querySelector(".gl-avatar-identicon"));
    const avatar = link?.querySelector(".gl-avatar-identicon");
    // GitLab UI chooses its project identicon class from entityId % 7 + 1.
    const expectedClass = "gl-avatar-identicon-bg" + (1 + id % 7);
    const identicon = Boolean(avatar && Number.isSafeInteger(id) && id > 0 &&
        avatar.innerText.trim() === name[0].toUpperCase() &&
        avatar.classList.replace(expectedClass, "gl-avatar-identicon-bg1"));

    const rows = [...document.querySelectorAll(".system-note")].filter(el => el.offsetWidth);
    const timeline = rows.length === events.length && rows.every((row, i) => {
        const [action, icon, variant] = i % 2 ? ["reopened", "issue-open-m", "success"] : ["closed", "issue-close", "info"];
        const use = row.querySelector(".system-note-icon-" + variant + " use");
        const href = use?.getAttribute("href") || use?.getAttribute("xlink:href");
        return href?.endsWith("#" + icon) && [...row.querySelectorAll("span.gl-break-anywhere")]
            .some(el => el.innerText.trim() === action);
    });
    let times = Number(normalize(header?.querySelector("time[datetime]"), created));
    if (timeline) rows.forEach((row, i) => {
        times += Number(normalize(row.querySelector("time[datetime]"), events[i]));
    });
    return {
        imported, secure: sections.includes("Secure"), monitor: sections.includes("Monitor"),
        analyze: sections.includes("Analyze"), identicon, timeline,
        rows: rows.length, expected_rows: events.length, verified_times: times,
    };
}

async function captureWorkItem(page, root, expected) {
    // The participant avatar and web fonts arrive after the initial timeline.
    await page.waitForFunction(count => {
        const img = document.querySelector('[data-testid="work-item-participants"] img');
        return img?.complete && document.querySelectorAll(".system-note").length >= count;
    }, expected.events.length, { timeout: 10000 }).catch(error => {
        if (error.name !== "TimeoutError") throw error; // Keep evidence of an incomplete page.
    });
    await page.evaluate(() => document.fonts.ready);
    const screenshot = async path => pixels(await page.screenshot({ animations: "disabled", caret: "hide", path }));
    const raw = await screenshot(root + "/work-item.png");
    const details = await page.evaluate(diagnose, expected);
    const diagnostic = await screenshot(root + "/work-item-normalized.png");
    writeFileSync(root + "/capture-details.json", JSON.stringify({
        raw: raw.hash, normalized: diagnostic.hash, details,
    }));
    return { width: 1450, height: 940, pixels_sha256: raw.hash };
}

function read(root) {
    const json = name => JSON.parse(readFileSync(root + "/" + name + ".json"));
    const capture = json("capture");
    if (capture === null) return {};
    const raw = pixels(readFileSync(root + "/work-item.png"));
    assert.deepEqual(capture, { width: 1450, height: 940, pixels_sha256: raw.hash });
    if (!existsSync(root + "/capture-details.json")) return { raw };
    const evidence = json("capture-details");
    const normalized = pixels(readFileSync(root + "/work-item-normalized.png"));
    assert.equal(evidence.raw, raw.hash);
    assert.equal(evidence.normalized, normalized.hash);
    return { raw, normalized, details: evidence.details };
}

function compare(ce, forge) {
    if (!ce || !forge) return null;
    let different_pixels = 0;
    for (let i = 0; i < ce.data.length; i += 4) {
        if (ce.data.readUInt32BE(i) !== forge.data.readUInt32BE(i)) ++different_pixels;
    }
    return { different_pixels, ce_sha256: ce.hash, forge_sha256: forge.hash };
}

module.exports = { captureWorkItem };
if (require.main === module) {
    assert.equal(process.argv.length, 4);
    const [ce, forge] = process.argv.slice(2).map(read);
    console.log(JSON.stringify({ width: 1450, height: 940, raw: compare(ce.raw, forge.raw),
        normalized: compare(ce.normalized, forge.normalized), ce: ce.details ?? null, forge: forge.details ?? null }));
}
