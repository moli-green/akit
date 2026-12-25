class Akit < Formula
  desc "AI-native, JSON-only, sandbox-enforced coreutils toolkit"
  homepage "https://github.com/moli-green/akit"
  version "0.3.1"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/moli-green/akit/releases/download/v#{version}/akit-v#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "90ac8e8088e6b337875358071e9587e5fa7f7527c7369487993520cb447c3c1e"
    else
      url "https://github.com/moli-green/akit/releases/download/v#{version}/akit-v#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "dbe639cecb35b246b8783bd95c8eb77b5e4a1e97d7e2661e4da70bb1df4977e5"
    end
  end

  on_linux do
    url "https://github.com/moli-green/akit/releases/download/v#{version}/akit-v#{version}-x86_64-unknown-linux-gnu.tar.gz"
    sha256 "d1be335272702a4f4cc2250ef7392be88474f4ffc4b923a72d2c704bf3475f66"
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
