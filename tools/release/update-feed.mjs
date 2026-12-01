#!/usr/bin/env node
// In-app update feed for the per-user MSI (owner decision 2026-11-30).
//
//   node update-feed.mjs verify <public-key> <file> <signature-file>
//   node update-feed.mjs write <public-key> <msi> <signature-file> <tag> <output>
//
// <public-key> is the base64 minisign key from tauri.conf.json
// (plugins.updater.pubkey). <signature-file> is the `.sig` that
// `tauri signer sign` writes. `write` verifies the signature first, then
// writes the `latest.json` the app reads from
// releases/download/<tag>/latest.json. It lists only the
// `windows-x86_64-msi` target, so an NSIS install never receives the MSI.
//
// The app verifies with the Tauri updater plugin (minisign-verify). This
// check repeats it with Node's Ed25519 and BLAKE2b, so a release signed with
// the wrong key or for other bytes fails here instead of in users' apps.
import { createHash, createPublicKey, verify } from "node:crypto";
import { readFileSync, writeFileSync, existsSync } from "node:fs";
import { basename } from "node:path";
import { fileURLToPath } from "node:url";

export const REPOSITORY_DOWNLOADS = "https://github.com/MrDesjardins/audiorouter/releases/download/";
export const MSI_TARGET = "windows-x86_64-msi";
const ED25519_SPKI_PREFIX = Buffer.from("302a300506032b6570032100", "hex");
const TAG = /^v(\d{1,6})\.(\d{1,6})\.(\d{1,6})$/;

function decodeBase64Text(value, what) {
  const text = Buffer.from(String(value).trim(), "base64").toString("utf8");
  if (!text.includes("\n")) throw new Error(`${what} is not a base64 minisign document`);
  return text.split(/\r?\n/);
}

/** `{ keyId, key }` from Tauri's base64-wrapped minisign public key. */
export function parsePublicKey(publicKey) {
  const lines = decodeBase64Text(publicKey, "public key");
  const raw = Buffer.from(lines[1] ?? "", "base64");
  if (raw.length !== 42 || raw.subarray(0, 2).toString("latin1") !== "Ed") {
    throw new Error("public key is not a minisign Ed25519 key");
  }
  const key = createPublicKey({
    key: Buffer.concat([ED25519_SPKI_PREFIX, raw.subarray(10)]),
    format: "der",
    type: "spki",
  });
  return { keyId: raw.subarray(2, 10), key };
}

/** Parsed minisign signature: algorithm, key id, signature, trusted comment. */
export function parseSignature(signature) {
  const lines = decodeBase64Text(signature, "signature");
  const raw = Buffer.from(lines[1] ?? "", "base64");
  const trustedPrefix = "trusted comment: ";
  const trusted = lines[2] ?? "";
  const global = Buffer.from(lines[3] ?? "", "base64");
  const algorithm = raw.subarray(0, 2).toString("latin1");
  if (raw.length !== 74 || (algorithm !== "Ed" && algorithm !== "ED")) {
    throw new Error("signature is not a minisign Ed25519 signature");
  }
  if (!trusted.startsWith(trustedPrefix) || global.length !== 64) {
    throw new Error("signature has no signed trusted comment");
  }
  return {
    algorithm,
    keyId: raw.subarray(2, 10),
    signature: raw.subarray(10),
    trustedComment: trusted.slice(trustedPrefix.length),
    globalSignature: global,
  };
}

/** Throws unless `signature` is a valid minisign signature of `data` by `publicKey`. */
export function verifyMinisign(publicKey, data, signature) {
  const key = parsePublicKey(publicKey);
  const parsed = parseSignature(signature);
  if (!key.keyId.equals(parsed.keyId)) throw new Error("signature was made with a different key");
  // "ED" signs the BLAKE2b-512 hash of the file; "Ed" signs the file itself.
  const message = parsed.algorithm === "ED" ? createHash("blake2b512").update(data).digest() : data;
  if (!verify(null, message, key.key, parsed.signature)) throw new Error("signature does not match the file");
  const comment = Buffer.concat([parsed.signature, Buffer.from(parsed.trustedComment, "utf8")]);
  if (!verify(null, comment, key.key, parsed.globalSignature)) {
    throw new Error("trusted comment signature does not match");
  }
  return parsed;
}

/** The `latest.json` for one release's MSI. */
export function buildFeed({ tag, signature, publishedAt = new Date() }) {
  const match = TAG.exec(tag);
  if (!match) throw new Error(`not a release tag: ${tag}`);
  const version = tag.slice(1);
  return {
    version,
    notes: `AudioRouter ${version}. See https://github.com/MrDesjardins/audiorouter/releases/tag/${tag}`,
    pub_date: publishedAt.toISOString().replace(/\.\d{3}Z$/, "Z"),
    platforms: {
      [MSI_TARGET]: {
        signature: String(signature).trim(),
        url: `${REPOSITORY_DOWNLOADS}${tag}/AudioRouter_${version}_x64.msi`,
      },
    },
  };
}

/**
 * Throws unless `feed` is exactly the manifest for `tag`: the MSI target
 * only, this repository's asset address, and a signature of `msiBytes` by
 * `publicKey`.
 */
export function checkFeed(feed, { tag, publicKey, msiBytes }) {
  const version = tag.slice(1);
  if (!TAG.test(tag) || feed?.version !== version) throw new Error("feed version does not match the release tag");
  const targets = Object.keys(feed.platforms ?? {});
  if (targets.length !== 1 || targets[0] !== MSI_TARGET) {
    throw new Error(`feed must list only ${MSI_TARGET}, found: ${targets.join(", ") || "none"}`);
  }
  const entry = feed.platforms[MSI_TARGET];
  const expectedUrl = `${REPOSITORY_DOWNLOADS}${tag}/AudioRouter_${version}_x64.msi`;
  if (entry.url !== expectedUrl) throw new Error(`feed URL must be ${expectedUrl}`);
  const parsed = verifyMinisign(publicKey, msiBytes, entry.signature);
  // The app sets requireSignedVersion: the signed trusted comment must name
  // this version (`tauri signer sign --app-version`), as the updater checks.
  const signed = signedVersion(parsed.trustedComment);
  if (signed === null) throw new Error("signature is not bound to a version (sign with --app-version)");
  if (signed !== version) throw new Error(`signature is for version ${signed}, not ${version}`);
}

/** The `version:` field of a verified trusted comment, as tauri-plugin-updater reads it. */
export function signedVersion(trustedComment) {
  const field = String(trustedComment)
    .split("\t")
    .find((part) => part.startsWith("version:"));
  return field === undefined ? null : field.slice("version:".length).replace(/^v/, "");
}

function main(argv) {
  const [command, publicKey, file, signatureFile, tag, output] = argv;
  if (command === "verify" && publicKey && file && signatureFile) {
    verifyMinisign(publicKey, readFileSync(file), readFileSync(signatureFile, "utf8"));
    console.log(`Verified the update signature of ${basename(file)}`);
    return;
  }
  if (command === "write" && publicKey && file && signatureFile && tag && output) {
    if (existsSync(output)) throw new Error(`refusing to overwrite ${output}`);
    const signature = readFileSync(signatureFile, "utf8");
    if (basename(file) !== `AudioRouter_${tag.slice(1)}_x64.msi`) throw new Error("MSI name does not match the tag");
    const feed = buildFeed({ tag, signature });
    checkFeed(feed, { tag, publicKey, msiBytes: readFileSync(file) });
    writeFileSync(output, `${JSON.stringify(feed, null, 2)}\n`, { encoding: "utf8" });
    console.log(`Wrote ${basename(output)} for ${tag}`);
    return;
  }
  if (command === "check" && publicKey && file && signatureFile && tag) {
    // check <public-key> <msi> <latest.json> <tag>
    const feed = JSON.parse(readFileSync(signatureFile, "utf8"));
    checkFeed(feed, { tag, publicKey, msiBytes: readFileSync(file) });
    console.log(`Verified latest.json for ${tag}`);
    return;
  }
  throw new Error(
    "usage: update-feed.mjs verify <key> <file> <sig> | write <key> <msi> <sig> <tag> <out> | check <key> <msi> <latest.json> <tag>",
  );
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  try {
    main(process.argv.slice(2));
  } catch (error) {
    console.error(`update-feed: ${error.message}`);
    process.exit(1);
  }
}
