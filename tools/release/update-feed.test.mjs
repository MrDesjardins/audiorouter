// node --test tools/release/update-feed.test.mjs
// Fixtures: a throwaway test key (public half only) and a file signed with it
// by `tauri signer sign --app-version 9.9.9` (Tauri CLI 2.12.4), plus the
// same file signed with no version and for 9.9.8. Never the release key.
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, copyFileSync, existsSync } from "node:fs";
import { execFileSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { buildFeed, checkFeed, MSI_TARGET, verifyMinisign } from "./update-feed.mjs";

const fixtures = fileURLToPath(new URL("./fixtures/update-feed/", import.meta.url));
const script = fileURLToPath(new URL("./update-feed.mjs", import.meta.url));
const msiName = "AudioRouter_9.9.9_x64.msi";
const testKey = readFileSync(join(fixtures, "test-key.pub"), "utf8").trim();
const otherKey = readFileSync(join(fixtures, "other-key.pub"), "utf8").trim();
const msi = readFileSync(join(fixtures, msiName));
const signature = readFileSync(join(fixtures, `${msiName}.sig`), "utf8");

test("accepts a Tauri signature made with the configured key", () => {
  const parsed = verifyMinisign(testKey, msi, signature);
  assert.equal(parsed.algorithm, "ED");
});

test("refuses another key, other bytes and a forged trusted comment", () => {
  assert.throws(() => verifyMinisign(otherKey, msi, signature), /different key/);
  assert.throws(() => verifyMinisign(testKey, Buffer.concat([msi, Buffer.from("x")]), signature), /does not match/);
  const lines = Buffer.from(signature, "base64").toString("utf8").split("\n");
  lines[2] = "trusted comment: timestamp:1\tfile:other.msi";
  const forged = Buffer.from(lines.join("\n"), "utf8").toString("base64");
  assert.throws(() => verifyMinisign(testKey, msi, forged), /trusted comment/);
  assert.throws(() => verifyMinisign(testKey, msi, "bm90IGEgc2lnbmF0dXJl"), /minisign/);
});

test("the feed lists only the MSI target at this repository's asset address", () => {
  const feed = buildFeed({ tag: "v9.9.9", signature, publishedAt: new Date("2026-11-30T12:00:00.123Z") });
  assert.deepEqual(Object.keys(feed.platforms), [MSI_TARGET]);
  assert.equal(
    feed.platforms[MSI_TARGET].url,
    "https://github.com/MrDesjardins/audiorouter/releases/download/v9.9.9/AudioRouter_9.9.9_x64.msi",
  );
  assert.equal(feed.version, "9.9.9");
  assert.equal(feed.pub_date, "2026-11-30T12:00:00Z");
  checkFeed(feed, { tag: "v9.9.9", publicKey: testKey, msiBytes: msi });
  assert.throws(() => buildFeed({ tag: "9.9.9", signature }), /release tag/);
});

test("a feed that would reach NSIS installs, another release or other bytes is refused", () => {
  const good = () => buildFeed({ tag: "v9.9.9", signature });
  const withGeneric = good();
  withGeneric.platforms["windows-x86_64"] = withGeneric.platforms[MSI_TARGET];
  assert.throws(() => checkFeed(withGeneric, { tag: "v9.9.9", publicKey: testKey, msiBytes: msi }), /only/);
  const otherUrl = good();
  otherUrl.platforms[MSI_TARGET].url = "https://example.com/AudioRouter_9.9.9_x64.msi";
  assert.throws(() => checkFeed(otherUrl, { tag: "v9.9.9", publicKey: testKey, msiBytes: msi }), /URL/);
  assert.throws(() => checkFeed(good(), { tag: "v9.9.8", publicKey: testKey, msiBytes: msi }), /version/);
  assert.throws(
    () => checkFeed(good(), { tag: "v9.9.9", publicKey: otherKey, msiBytes: msi }),
    /different key/,
  );
});

test("the signature must be bound to the feed's version (requireSignedVersion)", () => {
  const signedFor = (file) => buildFeed({ tag: "v9.9.9", signature: readFileSync(join(fixtures, file), "utf8") });
  // Signed with `--app-version 9.9.9`: accepted.
  checkFeed(signedFor(`${msiName}.sig`), { tag: "v9.9.9", publicKey: testKey, msiBytes: msi });
  // Same bytes and key, but no version in the signature: the app would refuse it.
  assert.throws(
    () => checkFeed(signedFor(`${msiName}.unversioned.sig`), { tag: "v9.9.9", publicKey: testKey, msiBytes: msi }),
    /not bound to a version/,
  );
  // Signed for 9.9.8, announced as 9.9.9: a replayed older release.
  assert.throws(
    () => checkFeed(signedFor(`${msiName}.wrong-version.sig`), { tag: "v9.9.9", publicKey: testKey, msiBytes: msi }),
    /for version 9\.9\.8/,
  );
});

test("the command line writes a checked latest.json and refuses a wrong key", () => {
  const work = mkdtempSync(join(tmpdir(), "audiorouter-update-feed-"));
  try {
    copyFileSync(join(fixtures, msiName), join(work, msiName));
    const output = join(work, "latest.json");
    execFileSync(process.execPath, [script, "write", testKey, join(work, msiName), join(fixtures, `${msiName}.sig`), "v9.9.9", output]);
    const feed = JSON.parse(readFileSync(output, "utf8"));
    checkFeed(feed, { tag: "v9.9.9", publicKey: testKey, msiBytes: msi });
    execFileSync(process.execPath, [script, "check", testKey, join(work, msiName), output, "v9.9.9"]);

    const rejected = join(work, "rejected.json");
    assert.throws(() =>
      execFileSync(
        process.execPath,
        [script, "write", otherKey, join(work, msiName), join(fixtures, `${msiName}.sig`), "v9.9.9", rejected],
        { stdio: "pipe" },
      ),
    );
    assert.equal(existsSync(rejected), false);
  } finally {
    rmSync(work, { recursive: true, force: true });
  }
});
