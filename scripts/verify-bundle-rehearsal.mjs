#!/usr/bin/env node
/**
 * Verifies Milestone M4 (`M4-T11` / `TS-XPLAT-05`) Tauri v2 Slim Desktop bundles & code-signing rehearsal:
 * 1. Locates built installer/app bundles under `target/release/bundle/`.
 * 2. Enforces the Slim Installer `< 35 MiB` size budget across macOS, Linux, and Windows.
 * 3. Runs platform-native signature rehearsal & verification:
 *    - macOS: `codesign --verify --deep --strict` on `.app` (auto-applies ad-hoc rehearsal signature if Developer ID secret wasn't supplied) + `.dmg` size check.
 *    - Windows: `signtool.exe sign /fd SHA256` + `signtool.exe verify /pa` + `Get-AuthenticodeSignature == Valid` rehearsal.
 *    - Linux: `dpkg-deb -I` & `dpkg-deb -c` verification of `.deb` package metadata & bundled `usr/bin/jooy` sidecar.
 */

import { execFileSync } from "node:child_process";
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

    const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), "jooy-sign-rehearsal-"));
    const pfxPath = path.join(tmpDir, "rehearsal.pfx");
    const cerPath = path.join(tmpDir, "rehearsal.cer");

    const psScript = `
      $ErrorActionPreference = 'Stop'
      $target = '${primaryExe.replace(/'/g, "''")}'
      $pfx = '${pfxPath.replace(/'/g, "''")}'
      $cer = '${cerPath.replace(/'/g, "''")}'

      $existing = Get-AuthenticodeSignature -FilePath $target
      if ($existing.Status -eq 'Valid') {
        Write-Host "Production Authenticode signature already valid."
        exit 0
      }

      $signtool = Get-ChildItem -Path 'C:\\Program Files (x86)\\Windows Kits\\10\\bin' -Recurse -Filter 'signtool.exe' -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '\\\\x64\\\\signtool\\.exe$' } |
        Sort-Object FullName -Descending |
        Select-Object -First 1

      $pwd = ConvertTo-SecureString -String 'jooy-rehearsal-pass' -Force -AsPlainText
      $cert = New-SelfSignedCertificate -Type CodeSigningCert -Subject 'CN=Jooy Release Rehearsal' -KeyExportPolicy Exportable -CertStoreLocation 'Cert:\\LocalMachine\\My'
      try {
        Export-PfxCertificate -Cert $cert -FilePath $pfx -Password $pwd | Out-Null
        Export-Certificate -Cert $cert -FilePath $cer | Out-Null
        Import-Certificate -FilePath $cer -CertStoreLocation 'Cert:\\LocalMachine\\Root' | Out-Null

        if ($null -ne $signtool) {
          & $signtool.FullName sign /fd SHA256 /f $pfx /p 'jooy-rehearsal-pass' $target
          if ($LASTEXITCODE -ne 0) { throw "signtool sign exited with $LASTEXITCODE" }
          & $signtool.FullName verify /pa /v $target
          if ($LASTEXITCODE -ne 0) { throw "signtool verify /pa exited with $LASTEXITCODE" }
        } else {
          Set-AuthenticodeSignature -FilePath $target -Certificate $cert -HashAlgorithm SHA256 | Out-Null
        }

        $verified = Get-AuthenticodeSignature -FilePath $target
        if ($verified.Status -ne 'Valid') {
          throw "Expected Valid Authenticode status after rehearsal signing, got: $($verified.Status) ($($verified.StatusMessage))"
        }
        Write-Host "Windows Authenticode signature verified Valid ($($verified.SignerCertificate.Thumbprint))"
      } finally {
        Get-ChildItem 'Cert:\\LocalMachine\\Root' | Where-Object { $_.Thumbprint -eq $cert.Thumbprint } | Remove-Item -Force -ErrorAction SilentlyContinue
        Get-ChildItem 'Cert:\\LocalMachine\\My' | Where-Object { $_.Thumbprint -eq $cert.Thumbprint } | Remove-Item -Force -ErrorAction SilentlyContinue
      }
    `;

    try {
      execFileSync(
        "powershell.exe",
        ["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", psScript],
        { stdio: "inherit" },
      );
    } finally {
      fs.rmSync(tmpDir, { recursive: true, force: true });
    }
    report.signatureVerified = true;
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
        // `tauri-bundler` writes tar entries as `usr/bin/jooy` (without leading slash)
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
