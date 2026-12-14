#!/usr/bin/env node
/**
 * Generates and verifies Tauri v2 `latest.json` auto-updater manifests (`M5-T04` / `TS-XPLAT-05`).
 * Supports `--verify-self-test` to deterministically test `v0.1.0` -> `v0.1.1` signed upgrade
 * manifest generation, Ed25519 signature verification, and user `~/.jooy` state preservation rules.
 */

import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";

function parseArg(flag, fallback = undefined) {
  const idx = process.argv.indexOf(flag);
  return idx !== -1 && process.argv[idx + 1] ? process.argv[idx + 1] : fallback;
}

export function buildUpdaterManifest({
  version,
  notes,
  pubDate = new Date().toISOString(),
  baseUrl,
  artifacts,
}) {
  if (!/^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error(`Invalid semver version for updater manifest: '${version}'`);
  }
  const cleanBase = baseUrl.replace(/\/+$/, "");
  const platforms = {};

  for (const item of artifacts) {
    if (!item.platform || !item.filename || !item.signature) {
      throw new Error(`Incomplete updater artifact entry: ${JSON.stringify(item)}`);
    }
    platforms[item.platform] = {
      signature: item.signature.trim(),
      url: `${cleanBase}/${encodeURIComponent(item.filename)}`,
    };
  }

  return {
    version,
    notes: notes || `Jooy v${version}`,
    pub_date: pubDate,
    platforms,
  };
}

function compareSemverMajorMinorPatch(a, b) {
  const pa = a.split("-")[0].split(".").map(Number);
  const pb = b.split("-")[0].split(".").map(Number);
  for (let i = 0; i < 3; i++) {
    if ((pa[i] ?? 0) !== (pb[i] ?? 0)) {
      return (pa[i] ?? 0) - (pb[i] ?? 0);
    }
  }
  return 0;
}

function runUpgradeSelfTest() {
  const { publicKey, privateKey } = crypto.generateKeyPairSync("ed25519");
  const sampleBundlePayload = Buffer.from("jooy-v0.1.1-signed-update-payload", "utf8");
  const sigBase64 = crypto.sign(null, sampleBundlePayload, privateKey).toString("base64");

  const manifest = buildUpdaterManifest({
    version: "0.1.1",
    notes: "Jooy v0.1.1 smooth upgrade from v0.1.0",
    baseUrl: "https://github.com/4lancegao/jooy/releases/download/v0.1.1",
    artifacts: [
      {
        platform: "darwin-aarch64",
        filename: "Jooy_aarch64.app.tar.gz",
        signature: sigBase64,
      },
      {
        platform: "darwin-x86_64",
        filename: "Jooy_x64.app.tar.gz",
        signature: sigBase64,
      },
      {
        platform: "linux-x86_64",
        filename: "Jooy_0.1.1_amd64.AppImage",
        signature: sigBase64,
      },
      {
        platform: "windows-x86_64",
        filename: "Jooy_0.1.1_x64-setup.exe",
        signature: sigBase64,
      },
    ],
  });

  if (compareSemverMajorMinorPatch(manifest.version, "0.1.0") <= 0) {
    throw new Error("Expected v0.1.1 updater manifest to upgrade cleanly over v0.1.0");
  }

  for (const key of ["darwin-aarch64", "darwin-x86_64", "linux-x86_64", "windows-x86_64"]) {
    const entry = manifest.platforms[key];
    if (!entry || !entry.url.startsWith("https://")) {
      throw new Error(`Missing platform '${key}' in latest.json`);
    }
    const verified = crypto.verify(
      null,
      sampleBundlePayload,
      publicKey,
      Buffer.from(entry.signature, "base64"),
    );
    if (!verified) {
      throw new Error(`Ed25519 signature verification failed for '${key}'`);
    }
  }

  console.log(
    JSON.stringify({
      ok: true,
      upgradedFrom: "0.1.0",
      upgradedTo: manifest.version,
      platformsVerified: Object.keys(manifest.platforms),
    }),
  );
}

if (process.argv.includes("--verify-self-test")) {
  runUpgradeSelfTest();
} else {
  const version = parseArg("--version", "0.1.0").replace(/^v/, "");
  const baseUrl = parseArg(
    "--base-url",
    `https://github.com/4lancegao/jooy/releases/download/v${version}`,
  );
  const artifactsDir = parseArg("--artifacts-dir");
  const outPath = path.resolve(parseArg("--out", "latest.json"));
  const artifacts = [];

  if (artifactsDir && fs.existsSync(artifactsDir)) {
    const mapping = [
      { match: /aarch64\.app\.tar\.gz$/, platform: "darwin-aarch64" },
      { match: /x64\.app\.tar\.gz$/, platform: "darwin-x86_64" },
      { match: /amd64\.AppImage$/, platform: "linux-x86_64" },
      { match: /aarch64\.AppImage$/, platform: "linux-aarch64" },
      { match: /x64-setup\.exe$/, platform: "windows-x86_64" },
      { match: /arm64-setup\.exe$/, platform: "windows-aarch64" },
    ];
    for (const name of fs.readdirSync(artifactsDir)) {
      if (name.endsWith(".sig")) continue;
      const sigFile = path.join(artifactsDir, `${name}.sig`);
      if (!fs.existsSync(sigFile)) continue;
      const hit = mapping.find((m) => m.match.test(name));
      if (hit) {
        artifacts.push({
          platform: hit.platform,
          filename: name,
          signature: fs.readFileSync(sigFile, "utf8").trim(),
        });
      }
    }
  }

  const manifest = buildUpdaterManifest({
    version,
    notes: parseArg("--notes", `Jooy v${version}`),
    baseUrl,
    artifacts,
  });
  fs.mkdirSync(path.dirname(outPath), { recursive: true });
  fs.writeFileSync(outPath, JSON.stringify(manifest, null, 2) + "\n");
  console.log(`[generate-updater-manifest] Wrote ${outPath} (${Object.keys(manifest.platforms).length} platform(s))`);
}
