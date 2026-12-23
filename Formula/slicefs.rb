# Homebrew formula of SliceFS v2.8.1, made by scripts/release/formula.sh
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
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.8.1/slicefs-v2.8.1-macos-universal.tar.gz"
      sha256 "ced69b0ec71d3c36828349439bdf25f4c8b70d4dcb41b12126226c041f1074db"
    end
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.8.1/slicefs-v2.8.1-macos-universal.tar.gz"
      sha256 "ced69b0ec71d3c36828349439bdf25f4c8b70d4dcb41b12126226c041f1074db"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.8.1/slicefs-v2.8.1-linux-x86_64-gnu.tar.gz"
      sha256 "d73a1c572a9efa8a5b8f99c0dd9ba3c57e60252079b164a985e9d7593533f8f5"
    end
    on_arm do
      url "https://github.com/o2alexanderfedin/slicefs/releases/download/v2.8.1/slicefs-v2.8.1-linux-aarch64-gnu.tar.gz"
      sha256 "05e13f572bdaadfe83a39f0ae8fbf5eec3f4916420b4db2d5edbd49babc42a58"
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
          https://github.com/o2alexanderfedin/slicefs/releases/tag/v2.8.1
      EOS
    end
  end

  test do
    assert_match "slicefs #{version}", shell_output("#{bin}/slicefs --version")
  end
end
