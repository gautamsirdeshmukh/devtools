/** Optional local UI regression: install playwright separately, then run `node scripts/schedules-browser.mjs`.
 * Uses only Vite's in-memory mock API; no credentials, AWS or external requests.
 */
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { chromium } from "playwright";

// The server runs with --strictPort, so a busy port fails the run instead of testing another app.
const port = Number(process.env.SCHEDULES_BROWSER_PORT) || 5187;
const origin = `http://127.0.0.1:${port}`;
const server = spawn(process.execPath, ["node_modules/vite/bin/vite.js", "--host", "127.0.0.1", "--port", String(port), "--strictPort"], { stdio: ["ignore", "pipe", "pipe"] });
let browser;
try {
  await new Promise((resolve, reject) => {
    const timeout = setTimeout(() => reject(new Error("Vite did not start")), 30_000);
    server.stdout.on("data", (data) => { if (data.toString().includes(String(port))) { clearTimeout(timeout); resolve(); } });
    server.stderr.on("data", (data) => process.stderr.write(data));
    server.on("exit", (code) => { clearTimeout(timeout); reject(new Error(`Vite exited ${code}`)); });
  });
  browser = await chromium.launch({ headless: true });
  const page = await browser.newPage({ viewport: { width: 1280, height: 1000 }, timezoneId: "UTC" });
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.route("**/*", async (route) => {
    const url = route.request().url();
    if (!url.startsWith(origin)) return route.abort();
    // Expose the unmodified MockApi instance for fixture setup and request assertions.
    if (new URL(url).pathname === "/src/api/index.ts") {
      const response = await route.fetch();
      const body = (await response.text()).replace("instance = new MockApi();", "instance = window.__scheduleApi = new MockApi();");
      assert(body.includes("window.__scheduleApi"));
      return route.fulfill({ response, body });
    }
    return route.continue();
  });
  await page.goto(`${origin}/#/schedules`);
  await page.getByRole("button", { name: "New schedule", exact: true }).waitFor();
  await page.evaluate(() => {
    window.__previews = [];
    window.__updates = [];
    const api = window.__scheduleApi;
    const preview = api.previewSchedule.bind(api);
    api.previewSchedule = (spec) => { window.__previews.push(spec); return preview(spec); };
    const update = api.updateSchedule.bind(api);
    api.updateSchedule = (id, changes, version) => { window.__updates.push({ id, changes, version }); return update(id, changes, version); };
  });

  await page.getByRole("button", { name: "New schedule", exact: true }).click();
  await page.getByLabel("Name", { exact: true }).fill("Browser regression job");
  await page.getByLabel("What should Strandly do?", { exact: true }).fill("Original prompt");
  await page.getByText("Next runs", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Create schedule", exact: true }).click();
  await page.getByRole("heading", { name: "Browser regression job", exact: true }).waitFor();
  await page.getByText("Schedule created", { exact: true }).waitFor();
  const createdId = await page.evaluate(() => window.__scheduleApi.schedules.find((j) => j.name === "Browser regression job").id);
  console.log("PASS create and live preview");

  await page.getByRole("button", { name: "Edit", exact: true }).click();
  await page.getByLabel("What should Strandly do?", { exact: true }).fill("Updated prompt");
  await page.waitForFunction((id) => window.__previews.some((p) => p.id === id && p.prompt === "Updated prompt"), createdId);
  assert.equal(await page.evaluate(() => window.__previews.some((p) => "jobId" in p)), false);
  await page.getByRole("button", { name: "Save changes", exact: true }).click();
  await page.getByText("Updated prompt", { exact: true }).waitFor();
  assert.equal(await page.evaluate(() => window.__updates.at(-1).version), 1);
  console.log("PASS edit sends id in preview and expected version in save");

  await page.getByRole("button", { name: "Run now", exact: true }).click();
  await page.getByText("Run started", { exact: true }).waitFor();
  await page.getByText("Run manually", { exact: true }).waitFor();
  assert(await page.locator(`a[href*="sched-${createdId}"]`).count() > 0);
  console.log("PASS run now and past-run session link");

  await page.getByRole("button", { name: "Revert", exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Revert", exact: true }).click();
  await page.getByText("Original prompt", { exact: true }).waitFor();
  console.log("PASS revision revert");

  await page.evaluate(() => {
    const api = window.__scheduleApi;
    const run = api.runSchedule.bind(api);
    window.__runCalls = 0;
    api.runSchedule = async (id) => {
      window.__runCalls++;
      await run(id);
      throw new TypeError("Failed to fetch");
    };
    const button = [...document.querySelectorAll("button")].find((b) => b.textContent.trim() === "Run now");
    button.click(); button.click();
  });
  await page.getByText(/It may still have started: check its chat and past runs before running it again/).waitFor();
  assert.equal(await page.evaluate(() => window.__runCalls), 1);
  console.log("PASS duplicate click prevented and unknown acceptance warns before retry");

  // A write against a job that changed since the page read it says so and reloads.
  await page.evaluate(() => { window.__scheduleApi.schedules.find((j) => j.name === "Browser regression job").version += 5; });
  await page.locator("label:has(input[role=switch])").first().click();
  await page.getByText("This schedule changed since you opened it", { exact: true }).waitFor();
  console.log("PASS a stale write shows the conflict and reloads");

  await page.waitForTimeout(800);
  await page.getByRole("button", { name: "Edit", exact: true }).click();
  await page.getByRole("button", { name: "Save changes", exact: true }).waitFor();
  await page.waitForTimeout(500);
  await page.evaluate(() => { window.__scheduleApi.schedules.find((j) => j.name === "Browser regression job").version += 1; });
  await page.getByLabel("What should Strandly do?", { exact: true }).fill("Conflicting edit");
  await page.getByRole("button", { name: "Save changes", exact: true }).click();
  await page.getByText("Someone else changed this schedule", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Reload", exact: true }).click();
  await page.waitForFunction(() => document.querySelector("textarea")?.value === "Original prompt");
  console.log("PASS a stale edit explains the 409 and Reload loads the latest version");
  await page.getByRole("button", { name: "Cancel", exact: true }).click();

  const completedId = await page.evaluate(() => {
    const api = window.__scheduleApi;
    const job = api.schedules.find((j) => j.kind === "once");
    Object.assign(job, { expression: "at(2000-01-01T09:00:37)", status: "completed", enabled: false });
    location.hash = `/schedules/${job.id}`;
    return job.id;
  });
  await page.getByText("None: it has completed.", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Edit", exact: true }).click();
  await page.getByText("This one-shot job has completed", { exact: true }).waitFor();
  assert.equal(await page.getByLabel("Time", { exact: true }).inputValue(), "09:00:37");
  await page.getByLabel("What should Strandly do?", { exact: true }).fill("Completed metadata edit");
  await page.getByLabel("Time", { exact: true }).fill("");
  await page.getByText("Fill in when it runs to see its next runs.", { exact: true }).waitFor();
  await page.getByLabel("Time", { exact: true }).fill("09:00:37");
  await page.getByText("No upcoming runs.", { exact: true }).waitFor();
  console.log("PASS clearing an incomplete expression resets the pending preview");
  await page.getByRole("button", { name: "Save changes", exact: true }).click();
  await page.getByText("Completed metadata edit", { exact: true }).waitFor();
  const metadata = await page.evaluate(() => window.__updates.at(-1));
  assert.deepEqual(metadata.changes, { prompt: "Completed metadata edit" });
  console.log("PASS completed past one-shot metadata edit preserves time/seconds and completed state");

  await page.getByRole("button", { name: "Edit", exact: true }).click();
  await page.getByLabel("Date", { exact: true }).fill("2099-01-02");
  await page.waitForFunction((id) => window.__previews.some((p) => p.id === id && p.expression === "at(2099-01-02T09:00:37)"), completedId);
  await page.getByText("No upcoming runs.", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Save changes", exact: true }).click();
  await page.getByText("at(2099-01-02T09:00:37)", { exact: true }).waitFor();
  await page.getByText("None: it has completed.", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Resume", exact: true }).click();
  await page.getByRole("switch").waitFor();
  await page.waitForFunction((id) => window.__scheduleApi.schedules.find((j) => j.id === id).status === "active", completedId);
  const next = await page.evaluate(async (id) => (await window.__scheduleApi.getSchedule(id)).job.next_runs, completedId);
  assert.deepEqual(next, ["2099-01-02T14:00:37.000Z"]);
  console.log("PASS future edit stays completed until explicit Resume; New York time resolves correctly");

  await page.setViewportSize({ width: 390, height: 844 });
  await page.getByRole("button", { name: "Edit", exact: true }).click();
  await page.getByLabel("What should Strandly do?", { exact: true }).fill("Mobile metadata edit");
  await page.getByRole("button", { name: "Save changes", exact: true }).click();
  await page.getByText("Mobile metadata edit", { exact: true }).waitFor();
  assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
  const toggle = page.locator("label:has(input[role=switch])").first();
  const toggleReady = () => page.waitForFunction(() => document.querySelector("input[role=switch]") && !document.querySelector("input[role=switch]").disabled);
  await toggleReady();
  await toggle.click();
  await page.waitForFunction((id) => window.__scheduleApi.schedules.find((j) => j.id === id).status === "paused", completedId);
  await toggleReady();
  await toggle.click();
  await page.waitForFunction((id) => window.__scheduleApi.schedules.find((j) => j.id === id).status === "active", completedId);
  // Every visible control on the phone is at least 44 px tall.
  const small = await page.evaluate(() =>
    [...document.querySelectorAll("main button, main a, main label:has(input[role=switch])")]
      .filter((el) => el.offsetParent !== null && !el.closest("dd"))
      .map((el) => [el.textContent.trim().slice(0, 30) || el.getAttribute("aria-label"), Math.round(el.getBoundingClientRect().height)])
      .filter(([, h]) => h < 44),
  );
  assert.deepEqual(small, [], `small targets: ${JSON.stringify(small)}`);
  await page.getByRole("button", { name: "More actions", exact: true }).click();
  await page.getByRole("menuitem", { name: "Delete schedule" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Delete", exact: true }).click();
  await page.getByText(/^Deleted /).waitFor();
  assert.equal(await page.evaluate((id) => window.__scheduleApi.schedules.some((j) => j.id === id), completedId), false);
  console.log("PASS mobile 390px edit/pause/resume/delete with 44px targets and no horizontal page overflow");

  await page.getByRole("button", { name: "New schedule", exact: true }).click();
  await page.getByLabel("Name", { exact: true }).fill("Mobile once job");
  await page.getByLabel("What should Strandly do?", { exact: true }).fill("One-time mobile task");
  await page.getByRole("radio", { name: "Once", exact: true }).click();
  await page.getByLabel("Date", { exact: true }).fill("2099-02-03");
  await page.getByLabel("Time", { exact: true }).fill("12:34:56");
  await page.getByText("Next runs", { exact: true }).waitFor();
  await page.getByRole("button", { name: "Create schedule", exact: true }).click();
  await page.getByRole("heading", { name: "Mobile once job", exact: true }).waitFor();
  assert.equal(await page.evaluate(() => window.__scheduleApi.schedules.find((j) => j.name === "Mobile once job").expression), "at(2099-02-03T12:34:56)");
  console.log("PASS mobile one-shot create with second-precision preview");

  // A recurring job with an end date sends expires_at at the end of that local day.
  await page.setViewportSize({ width: 1280, height: 1000 });
  await page.evaluate(() => { location.hash = "/schedules?new"; });
  await page.getByLabel("Name", { exact: true }).fill("Ends job");
  await page.getByLabel("What should Strandly do?", { exact: true }).fill("Weekly task");
  await page.getByRole("radio", { name: "Weekly", exact: true }).click();
  await page.getByRole("radio", { name: "Thursday", exact: true }).click();
  await page.getByRole("button", { name: /More options/ }).click();
  await page.getByLabel("End date", { exact: true }).fill("2099-03-05");
  await page.getByRole("button", { name: "Create schedule", exact: true }).click();
  await page.getByRole("heading", { name: "Ends job", exact: true }).waitFor();
  const ends = await page.evaluate(() => window.__scheduleApi.schedules.find((j) => j.name === "Ends job"));
  assert.equal(ends.expression, "cron(0 9 ? * THU *)");
  assert.equal(ends.expires_at, "2099-03-06T00:00:00Z");
  console.log("PASS weekly day picker and end date");

  assert.deepEqual(errors, []);
  console.log("PASS no browser runtime errors; all scheduler browser regressions passed");
} finally {
  await browser?.close();
  server.kill("SIGTERM");
}
