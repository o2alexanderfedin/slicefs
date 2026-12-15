# Homebrew formula of SliceFS v2.6.0, made by scripts/release/formula.sh
# from the SHA256SUMS file of the release. Do not edit: make it again.
# Install: brew tap o2alexanderfedin/slicefs https://github.com/o2alexanderfedin/slicefs
#          brew install o2alexanderfedin/slicefs/slicefs

# Homebrew formulae cannot depend on a cask. The macOS binary loads
# libfuse-t.dylib from /usr/local/lib, where the FUSE-T installer puts it.
class FuseTRequirement < Requirement
  fatal true

  satisfy(build_env: false) { File.exist?("/usr/local/lib/libfuse-t.dylib") }

  def message
    <<~EOS
      SliceFS needs FUSE-T on macOS. Install it first:
        brew install --cask macos-fuse-t/cask/fuse-t
    EOS
  end
end

class Slicefs < Formula
  desc "Deduplicating file system, mounted with FUSE"
  homepage "https://github.com/o2alexanderfedin/slicefs"

  # One universal archive for both macOS architectures.
  on_macos do
    depends_on FuseTRequirement

    on_arm do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.6.0/slicefs-v2.6.0-macos-universal.tar.gz"
      sha256 "9fbcb9b6a69de19ac4230ae2de63dc7b544cd20ae7c83afff129e0e69c985527"
    end
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.6.0/slicefs-v2.6.0-macos-universal.tar.gz"
      sha256 "9fbcb9b6a69de19ac4230ae2de63dc7b544cd20ae7c83afff129e0e69c985527"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.6.0/slicefs-v2.6.0-linux-x86_64-gnu.tar.gz"
      sha256 "32e963ca00e8c03755fa7333c52f160fbb720fdebe89c77c6aa07667c0137d59"
    end
    on_arm do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.6.0/slicefs-v2.6.0-linux-aarch64-gnu.tar.gz"
      sha256 "9a801f9be3035e707fd8741eba41b1d1209f7a59220e25cdb1ec128b2a156925"
    end
  end

  def install
    bin.install "slicefs"
    man1.install "slicefs.1"
    man1.install Dir["man/*.1"]
    bash_completion.install "completions/slicefs.bash" => "slicefs"
    zsh_completion.install "completions/_slicefs"
    fish_completion.install "completions/slicefs.fish"
  end

  def caveats
    on_linux do
      <<~EOS
        SliceFS mounts with FUSE 3. Install the fuse3 package of your
        distribution: it gives the fusermount3 tool.
        This build needs a minimum glibc version. The release notes give it:
          https://github.com/o2alexanderfedin/slicefs/releases/tag/v2.6.0
      EOS
    end
  end

  test do
    assert_match "slicefs #{version}", shell_output("#{bin}/slicefs --version")
  end
end
