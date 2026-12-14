# typed: strict
# frozen_string_literal: true

# Homebrew formula template for Jooy CLI (`M5-T05`).
# SHA-256 digests are populated automatically by `.github/workflows/release.yml` on tag release.
class Jooy < Formula
  desc "Open-source, local-first, agent-native AI App Builder (CLI + Daemon + MCP Server)"
  homepage "https://github.com/4lancegao/jooy"
  version "0.1.0"
  license "Apache-2.0"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/4lancegao/jooy/releases/download/v#{version}/jooy-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_RELEASE_SHA256_AARCH64_APPLE_DARWIN"
    else
      url "https://github.com/4lancegao/jooy/releases/download/v#{version}/jooy-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_RELEASE_SHA256_X86_64_APPLE_DARWIN"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/4lancegao/jooy/releases/download/v#{version}/jooy-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_RELEASE_SHA256_AARCH64_UNKNOWN_LINUX_GNU"
    else
      url "https://github.com/4lancegao/jooy/releases/download/v#{version}/jooy-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_RELEASE_SHA256_X86_64_UNKNOWN_LINUX_GNU"
    end
  end

  def install
    bin.install "jooy"
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/jooy --version")
  end
end
