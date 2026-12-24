# Homebrew formula of SliceFS v2.9.1, made by scripts/release/formula.sh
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
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.9.1/slicefs-v2.9.1-macos-universal.tar.gz"
      sha256 "1114d56365e188118f00ccc5be449e07a73a756e9ba1b2f9a2391217acc18be5"
    end
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.9.1/slicefs-v2.9.1-macos-universal.tar.gz"
      sha256 "1114d56365e188118f00ccc5be449e07a73a756e9ba1b2f9a2391217acc18be5"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.9.1/slicefs-v2.9.1-linux-x86_64-gnu.tar.gz"
      sha256 "d426b1cf699053b4e1d5ad75715bb85bb321689bf64d7a1ba670bd2a03dfcfbb"
    end
    on_arm do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.9.1/slicefs-v2.9.1-linux-aarch64-gnu.tar.gz"
      sha256 "cd934f9ac13ee0757f4e6a3ec9771e22b0f86e617a1a8ee7ee47d76246199ee8"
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
          https://github.com/o2alexanderfedin/slicefs/releases/tag/v2.9.1
      EOS
    end
  end

  test do
    assert_match "slicefs #{version}", shell_output("#{bin}/slicefs --version")
  end
end
