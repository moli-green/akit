class Akit < Formula
  desc "AI-native, JSON-only, sandbox-enforced coreutils toolkit"
  homepage "https://github.com/moli-green/akit"
  version "0.3.0"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/moli-green/akit/releases/download/v#{version}/akit-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "<SHA256_ARM64_MACOS>"
    else
      url "https://github.com/moli-green/akit/releases/download/v#{version}/akit-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "<SHA256_X86_64_MACOS>"
    end
  end

  on_linux do
    url "https://github.com/moli-green/akit/releases/download/v#{version}/akit-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
    sha256 "<SHA256_X86_64_LINUX>"
  end

  def install
    bin.install "akit"
    doc.install "README.md", "SKILL.md", "LICENSE"
  end

  def caveats
    <<~EOS
      To teach your AI coding agent how to use akit, export the embedded skill:
        mkdir -p ~/.gemini/config/skills/akit
        akit skill > ~/.gemini/config/skills/akit/SKILL.md
    EOS
  end

  test do
    output = shell_output("#{bin}/akit schema")
    assert_match '"ok":true', output
  end
end
