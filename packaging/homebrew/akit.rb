class Akit < Formula
  desc "AI-native, JSON-only, sandbox-enforced coreutils toolkit"
  homepage "https://github.com/moli-green/akit"
  version "0.3.0"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/moli-green/akit/releases/download/v#{version}/akit-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "31081bb16047aa664cba0e27d1b0620cbad757f2b9255169f3940b9a0e444672"
    else
      url "https://github.com/moli-green/akit/releases/download/v#{version}/akit-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "f30cc2dc00ed0f33ae912999cff5cdb8d5e57d5d9cab92ac96f74d8112561a9a"
    end
  end

  on_linux do
    url "https://github.com/moli-green/akit/releases/download/v#{version}/akit-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
    sha256 "6a58c87dad465b43b12297897fc62fc24eb29a6288b30154eac03e4806881855"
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
