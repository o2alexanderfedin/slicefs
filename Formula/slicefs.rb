# Homebrew formula of SliceFS v2.8.2, made by scripts/release/formula.sh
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
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.8.2/slicefs-v2.8.2-macos-universal.tar.gz"
      sha256 "ba82331f431955fa0bf1f7c9d596bf70ca6cf73b7aca8400ac3387fba206d6dd"
    end
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.8.2/slicefs-v2.8.2-macos-universal.tar.gz"
      sha256 "ba82331f431955fa0bf1f7c9d596bf70ca6cf73b7aca8400ac3387fba206d6dd"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.8.2/slicefs-v2.8.2-linux-x86_64-gnu.tar.gz"
      sha256 "d59c75360839b0470944990153541f6daa1009191958389baa8de9a35f2c6d9e"
    end
    on_arm do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.8.2/slicefs-v2.8.2-linux-aarch64-gnu.tar.gz"
      sha256 "8b1cbe471aee7a42d74aeade7c08ea7936e57ffde2371bad0d9f398e267a319c"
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
          https://github.com/o2alexanderfedin/slicefs/releases/tag/v2.8.2
      EOS
    end
  end

  test do
    assert_match "slicefs #{version}", shell_output("#{bin}/slicefs --version")
  end
end
