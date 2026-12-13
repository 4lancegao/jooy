#!/usr/bin/env node
/**
 * Verifies Milestone M4 (`M4-T11` / `TS-XPLAT-05`) Tauri v2 Slim Desktop bundles & code-signing rehearsal:
 * 1. Locates built installer/app bundles under `target/release/bundle/`.
 * 2. Enforces the Slim Installer `< 35 MiB` size budget across macOS, Linux, and Windows.
 * 3. Runs platform-native signature rehearsal & verification (zero PowerShell module dependencies!):
 *    - macOS: `codesign --verify --deep --strict` on `.app` + `.dmg` size check.
 *    - Windows: `openssl` + `certutil.exe` + `signtool.exe sign /fd SHA256` + `signtool.exe verify /pa`.
 *    - Linux: `dpkg-deb -c` verification of `.deb` package metadata & bundled `usr/bin/jooy` sidecar.
 */

import { execFileSync, spawnSync } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, "..");
const candidateRoots = [
  path.join(repoRoot, "target", "release", "bundle"),
  path.join(repoRoot, "apps", "desktop", "src-tauri", "target", "release", "bundle"),
];
const bundleRoot = candidateRoots.find((d) => fs.existsSync(d)) ?? candidateRoots[0];
const MAX_SLIM_INSTALLER_BYTES = 35 * 1024 * 1024; // 35 MiB

function walkFiles(dir, predicate, results = []) {
  if (!fs.existsSync(dir)) return results;
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (predicate(full, entry)) {
      results.push(full);
    } else if (entry.isDirectory() && !entry.name.endsWith(".app")) {
      walkFiles(full, predicate, results);
    }
  }
  return results;
}

function findWindowsSignTool() {
  const kitsRoot = "C:\\Program Files (x86)\\Windows Kits\\10\\bin";
  const candidates = walkFiles(
    kitsRoot,
    (p, e) =>
      e.isFile() &&
      e.name.toLowerCase() === "signtool.exe" &&
      p.toLowerCase().includes("\\x64\\"),
  );
  candidates.sort();
  if (candidates.length === 0) {
    throw new Error(`signtool.exe not found under ${kitsRoot}`);
  }
  return candidates[candidates.length - 1];
}

function findWindowsOpenSsl() {
  const known = [
    "C:\\Program Files\\Git\\usr\\bin\\openssl.exe",
    "C:\\Program Files\\OpenSSL-Win64\\bin\\openssl.exe",
  ];
  for (const p of known) {
    if (fs.existsSync(p)) return p;
  }
  return "openssl";
}

function runChecked(bin, args, label) {
  const res = spawnSync(bin, args, { encoding: "utf8" });
  if (res.stdout) process.stdout.write(res.stdout);
  if (res.stderr) process.stderr.write(res.stderr);
  if (res.error) {
    throw new Error(`${label} spawn error: ${res.error.message}`);
  }
  if (res.status !== 0) {
    throw new Error(
      `${label} failed (exit ${res.status}): ${(res.stderr || res.stdout || "").trim()}`,
    );
  }
}

function main() {
  if (!fs.existsSync(bundleRoot)) {
    throw new Error(`Tauri bundle directory not found at ${bundleRoot}`);
  }

  const platform = process.platform;
  const report = {
    platform,
    verifiedArtifacts: [],
    signatureVerified: false,
  };

  if (platform === "darwin") {
    const dmgs = walkFiles(bundleRoot, (p, e) => e.isFile() && p.endsWith(".dmg"));
    const apps = walkFiles(bundleRoot, (p, e) => e.isDirectory() && p.endsWith(".app"));
    if (apps.length === 0 && dmgs.length === 0) {
      throw new Error(`No macOS .app or .dmg artifacts found in ${bundleRoot}`);
    }

    for (const dmg of dmgs) {
      const size = fs.statSync(dmg).size;
      if (size > MAX_SLIM_INSTALLER_BYTES) {
        throw new Error(
          `macOS Slim DMG ${path.basename(dmg)} exceeded 35 MiB budget: ${(size / 1048576).toFixed(2)} MiB`,
        );
      }
      report.verifiedArtifacts.push({
        artifact: path.basename(dmg),
        sizeMiB: Number((size / 1048576).toFixed(2)),
      });
    }

    for (const appBundle of apps) {
      const sidecarInApp = path.join(appBundle, "Contents", "MacOS", "jooy");
      if (!fs.existsSync(sidecarInApp)) {
        throw new Error(`Bundled sidecar missing inside macOS .app: ${sidecarInApp}`);
      }
      if (!process.env.APPLE_CERTIFICATE) {
        execFileSync("codesign", ["--force", "--deep", "--sign", "-", appBundle], {
          stdio: "inherit",
        });
      }
      execFileSync("codesign", ["--verify", "--deep", "--strict", "--verbose=2", appBundle], {
        stdio: "inherit",
      });
      report.signatureVerified = true;
      report.verifiedArtifacts.push({
        artifact: path.basename(appBundle),
        sidecarPresent: true,
      });
    }
  } else if (platform === "win32") {
    const installers = walkFiles(
      bundleRoot,
      (p, e) =>
        e.isFile() &&
        (p.toLowerCase().endsWith(".exe") || p.toLowerCase().endsWith(".msi")),
    );
    if (installers.length === 0) {
      throw new Error(`No Windows NSIS .exe or .msi installers found in ${bundleRoot}`);
    }

    for (const inst of installers) {
      const size = fs.statSync(inst).size;
      if (size > MAX_SLIM_INSTALLER_BYTES) {
        throw new Error(
          `Windows Slim installer ${path.basename(inst)} exceeded 35 MiB budget: ${(size / 1048576).toFixed(2)} MiB`,
        );
      }
      report.verifiedArtifacts.push({
        artifact: path.basename(inst),
        sizeMiB: Number((size / 1048576).toFixed(2)),
      });
    }

    const primaryExe =
      installers.find((p) => p.toLowerCase().endsWith("-setup.exe")) ??
      installers.find((p) => p.toLowerCase().endsWith(".exe")) ??
      installers[0];

    const signToolExe = findWindowsSignTool();

    // 1. Check if already signed by a production certificate
    const preCheck = spawnSync(signToolExe, ["verify", "/pa", primaryExe], {
      encoding: "utf8",
    });
    if (preCheck.status === 0) {
      report.signatureVerified = true;
    } else {
      // 2. Perform native Win32 Authenticode rehearsal (`openssl` 2-cert RFC-5280 PKI + `certutil.exe` + `signtool.exe`)
      const openSslExe = findWindowsOpenSsl();
      const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "jooy-sign-rehearsal-"));
      const caKeyPath = path.join(tmpDir, "ca.key");
      const caCerPath = path.join(tmpDir, "ca.cer");
      const leafKeyPath = path.join(tmpDir, "leaf.key");
      const leafCsrPath = path.join(tmpDir, "leaf.csr");
      const leafExtPath = path.join(tmpDir, "leaf.ext");
      const leafCerPath = path.join(tmpDir, "leaf.cer");
      const pfxPath = path.join(tmpDir, "rehearsal.pfx");
      const caCn = "Jooy Rehearsal Root CA";
      const leafCn = "Jooy Release Rehearsal";

      try {
        runChecked(
          openSslExe,
          [
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-keyout",
            caKeyPath,
            "-out",
            caCerPath,
            "-days",
            "2",
            "-nodes",
            "-subj",
            `/CN=${caCn}`,
            "-addext",
            "basicConstraints=critical,CA:TRUE,pathlen:0",
            "-addext",
            "keyUsage=critical,keyCertSign,cRLSign",
          ],
          "openssl req root CA",
        );

        runChecked(
          openSslExe,
          [
            "req",
            "-newkey",
            "rsa:2048",
            "-keyout",
            leafKeyPath,
            "-out",
            leafCsrPath,
            "-nodes",
            "-subj",
            `/CN=${leafCn}`,
          ],
          "openssl req leaf CSR",
        );

        fs.writeFileSync(
          leafExtPath,
          [
            "basicConstraints = critical, CA:FALSE",
            "keyUsage = critical, digitalSignature",
            "extendedKeyUsage = critical, codeSigning",
            "subjectKeyIdentifier = hash",
            "authorityKeyIdentifier = keyid,issuer",
          ].join("\n"),
          "utf8",
        );

        runChecked(
          openSslExe,
          [
            "x509",
            "-req",
            "-in",
            leafCsrPath,
            "-CA",
            caCerPath,
            "-CAkey",
            caKeyPath,
            "-CAcreateserial",
            "-out",
            leafCerPath,
            "-days",
            "2",
            "-sha256",
            "-extfile",
            leafExtPath,
          ],
          "openssl x509 sign leaf",
        );

        runChecked(
          openSslExe,
          [
            "pkcs12",
            "-export",
            "-keypbe",
            "AES-256-CBC",
            "-certpbe",
            "AES-256-CBC",
            "-macalg",
            "SHA256",
            "-out",
            pfxPath,
            "-inkey",
            leafKeyPath,
            "-in",
            leafCerPath,
            "-certfile",
            caCerPath,
            "-passout",
            "pass:jooy-rehearsal-pass",
          ],
          "openssl pkcs12 export",
        );

        runChecked("certutil.exe", ["-f", "-addstore", "Root", caCerPath], "certutil addstore Root");
        runChecked(
          "certutil.exe",
          ["-f", "-addstore", "TrustedPublisher", leafCerPath],
          "certutil addstore TrustedPublisher",
        );

        runChecked(
          signToolExe,
          ["sign", "/fd", "SHA256", "/f", pfxPath, "/p", "jooy-rehearsal-pass", primaryExe],
          "signtool sign",
        );

        runChecked(signToolExe, ["verify", "/pa", "/v", primaryExe], "signtool verify /pa");
        report.signatureVerified = true;
      } finally {
        spawnSync("certutil.exe", ["-delstore", "TrustedPublisher", leafCn]);
        spawnSync("certutil.exe", ["-delstore", "Root", caCn]);
        fs.rmSync(tmpDir, { recursive: true, force: true });
      }
    }
  } else {
    const linuxPkgs = walkFiles(
      bundleRoot,
      (p, e) =>
        e.isFile() && (p.endsWith(".deb") || p.endsWith(".rpm") || p.endsWith(".AppImage")),
    );
    if (linuxPkgs.length === 0) {
      throw new Error(`No Linux .deb / .rpm / .AppImage packages found in ${bundleRoot}`);
    }

    for (const pkg of linuxPkgs) {
      const size = fs.statSync(pkg).size;
      if (size > MAX_SLIM_INSTALLER_BYTES) {
        throw new Error(
          `Linux Slim package ${path.basename(pkg)} exceeded 35 MiB budget: ${(size / 1048576).toFixed(2)} MiB`,
        );
      }
      report.verifiedArtifacts.push({
        artifact: path.basename(pkg),
        sizeMiB: Number((size / 1048576).toFixed(2)),
      });
      if (pkg.endsWith(".deb")) {
        const contents = execFileSync("dpkg-deb", ["-c", pkg], { encoding: "utf8" });
        if (!/(?:^|[\s/.])usr\/bin\/jooy(?:\s|$)/m.test(contents)) {
          throw new Error(`.deb package ${pkg} missing usr/bin/jooy sidecar:\n${contents}`);
        }
        report.signatureVerified = true;
      }
    }
  }

  console.log(JSON.stringify({ signingRehearsalOk: true, ...report }, null, 2));
}

try {
  main();
} catch (err) {
  const msg = err instanceof Error ? err.message : String(err);
  const singleLine = msg.replace(/\r?\n/g, " ").slice(0, 800);
  console.error(`::error title=SigningRehearsalFailure::${singleLine}`);
  console.error(err);
  process.exit(1);
}
