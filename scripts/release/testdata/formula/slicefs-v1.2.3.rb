# Homebrew formula of SliceFS v1.2.3, made by scripts/release/formula.sh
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
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v1.2.3/slicefs-v1.2.3-macos-universal.tar.gz"
      sha256 "9a05177bff2bd0327f4d4c9977a42738e0592afb830fac6097621c61eeb73725"
    end
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v1.2.3/slicefs-v1.2.3-macos-universal.tar.gz"
      sha256 "9a05177bff2bd0327f4d4c9977a42738e0592afb830fac6097621c61eeb73725"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v1.2.3/slicefs-v1.2.3-linux-x86_64-gnu.tar.gz"
      sha256 "d5bcc4a111fe1d66333a2b943323a4e739f7144792fd480e46c4fecd64eb8623"
    end
    on_arm do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v1.2.3/slicefs-v1.2.3-linux-aarch64-gnu.tar.gz"
      sha256 "98b83691899506e3717ede5aa393c0b851577d1f83ad342f22fb4be5a3cf2252"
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
          https://github.com/o2alexanderfedin/slicefs/releases/tag/v1.2.3
      EOS
    end
  end

  test do
    assert_match "slicefs #{version}", shell_output("#{bin}/slicefs --version")
  end
end
