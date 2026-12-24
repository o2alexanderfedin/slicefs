# Homebrew formula of SliceFS v2.9.0, made by scripts/release/formula.sh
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
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.9.0/slicefs-v2.9.0-macos-universal.tar.gz"
      sha256 "4b9bc7a6a00064accb9d42232bcc1b486e3dfa711a51917b6231b8e3aaca4286"
    end
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.9.0/slicefs-v2.9.0-macos-universal.tar.gz"
      sha256 "4b9bc7a6a00064accb9d42232bcc1b486e3dfa711a51917b6231b8e3aaca4286"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.9.0/slicefs-v2.9.0-linux-x86_64-gnu.tar.gz"
      sha256 "d321c77116950685873d24d2c305a121fda98f6409d0973933c054870f070b11"
    end
    on_arm do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.9.0/slicefs-v2.9.0-linux-aarch64-gnu.tar.gz"
      sha256 "f83c5a19eb6fc1faf1b8ee6c58e644eb3c5c1f3aa8ca17a40a7e5de2842622f1"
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
          https://github.com/o2alexanderfedin/slicefs/releases/tag/v2.9.0
      EOS
    end
  end

  test do
    assert_match "slicefs #{version}", shell_output("#{bin}/slicefs --version")
  end
end
