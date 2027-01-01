// Optional headless test. Always uses a fresh local deployment and browser.
const { chromium } = require("playwright");
const { execFileSync, spawn } = require("node:child_process");
const fs = require("node:fs");
const net = require("node:net");
const path = require("node:path");
const assert = require("node:assert/strict");
const { once } = require("node:events");
const { setTimeout: delay } = require("node:timers/promises");

async function testDashboard() {
  const bin = path.resolve("target/debug/locusd");
  const dir = fs.mkdtempSync(path.resolve("target/dashboard-test-"));
  const tmp = net.createServer().listen(0, "127.0.0.1");
  await once(tmp, "listening");
  const port = tmp.address().port;
  tmp.close();
  const origin = "https://localhost:" + port;
  const env = { PATH: process.env.PATH, LOCUS_CONFIG: dir };
  const owner = execFileSync(bin, ["init"], { env, encoding: "utf8" }).trim();
  const server = spawn(bin, ["serve", "--bind", "127.0.0.1:" + port, "--origin", origin], {
    env,
    stdio: "ignore",
  });
  let browser;
  try {
    browser = await chromium.launch({ executablePath: process.env.CHROMIUM });
    // Local, generated CA in a temporary test browser only. tests/cli.rs
    // verifies both TLS rejection and trust using the actual CA certificate.
    const page = await browser.newPage({ ignoreHTTPSErrors: true, viewport: { width: 1440, height: 900 } });
    page.setDefaultTimeout(12000);
    const errors = [];
    page.on("pageerror", (error) => errors.push(error.message));
    const by = (name, scope = page) => scope.getByRole("button", { name, exact: true });
    const fill = (name, text) => page.locator('dialog [name="' + name + '"]').fill(text);
    const dialog = page.getByRole("dialog");
    const click = (name) => by(name, dialog).click();
    const closed = () => dialog.waitFor({ state: "hidden" });
    const field = (name) => page.locator('dialog [name="' + name + '"]');
    for (let i = 0; i < 30; i++) {
      try {
        await page.goto(origin);
        break;
      } catch (error) {
        if (i === 29) throw error;
        await delay(100);
      }
    }
    await page.getByLabel("Owner token").fill(owner);
    await by("Unlock vault").click();
    await by("Create dimension").click();
    await fill("path", "career/goals");
    await click("Create dimension");
    await closed();
    await page.locator(".pagehead [data-action=addParam]").click();
    await fill("key", "next_role");
    await field("type").selectOption("json");
    await fill("value", '{"role":"<strong>Designer</strong>"}');
    await field("sensitivity").selectOption("sensitive");
    await click("Add parameter");
    await closed();
    await by("Reveal value for next_role").click();
    await page
      .getByText(/<strong>Designer<\/strong>/)
      .first()
      .waitFor();
    await by("next_role").click();
    await click("Edit");
    await fill("value", '{"role":"Lead"}');
    await click("Save changes");
    await closed();
    await by("Actions for next_role").click();
    await by("Version history").click();
    await dialog.getByText("Version 2 · Current").waitFor();
    await dialog.getByText(/<strong>Designer<\/strong>/).waitFor();
    await click("Close");
    await by("Agents").click();
    await page.locator(".pagehead [data-action=addAgent]").click();
    await fill("name", "QA agent");
    await click("Create agent");
    await page.locator("#token").waitFor();
    const token = await page.locator("#token").textContent();
    const agentList = async () =>
      (
        await page.request.get(origin + "/api/v1/parameters", {
          headers: { Authorization: "Bearer " + token },
        })
      ).json();
    assert.deepEqual(await agentList(), []);
    await click("Grant access");
    await field("dimension").selectOption("career/goals");
    await field("key").selectOption("next_role");
    await field("sensitive").check();
    await click("Grant access");
    await closed();
    assert.equal((await agentList())[0].value.role, "Lead");
    await by("Revoke").click();
    await click("Revoke");
    await closed();
    assert.deepEqual(await agentList(), []);
    await by("Access logs").click();
    await page.getByText("parameter.list").first().waitFor();
    await by("Context vault").click();
    await page.getByPlaceholder("Search parameters…").fill("next_role");
    await page.setViewportSize({ width: 390, height: 844 });
    await by("next_role").waitFor();
    assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);
    await by("Actions for next_role").click();
    await by("Delete").click();
    await click("Delete");
    await closed();
    await by("Toggle sidebar").click();
    await page.locator(".profile").click();
    await by("Lock vault").click();
    await page.getByLabel("Owner token").waitFor();
    assert.deepEqual(errors, []);
    console.log("Dashboard workflows passed");
  } finally {
    if (browser) await browser.close();
    server.kill();
    fs.rmSync(dir, { recursive: true, force: true });
  }
}
testDashboard().catch((err) => {
  console.error(err);
  process.exitCode = 1;
});
