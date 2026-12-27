class Ail < Formula
  desc "Agent-Native compiled systems & AI programming language (zero-dependency native compiler)"
  homepage "https://github.com/parsashabani6/ail-lang"
  url "https://github.com/parsashabani6/ail-lang/archive/refs/tags/v1.0.0.tar.gz"
  version "1.0.0"
  sha256 "REPLACE_WITH_RELEASE_TARBALL_SHA256"
  license any_of: ["MIT", "Apache-2.0"]

  depends_on "rust" => :build

  def install
    # Zero external crates / zero cargo: compiles directly via rustc
    system "sh", "ailc-rs/build.sh"
    bin.install "ailc-rs/target/ailc-rs"
    (share/"ail").install "runtime"
    (share/"ail").install "stdlib"
    (share/"ail").install "AIL_SPEC_MINI.md"
  end

  def caveats
    <<~EOS
      AIL runtime and stdlib were installed to:
        #{HOMEBREW_PREFIX}/share/ail

      Set AIL_RUNTIME_DIR if compiling outside a repo checkout:
        export AIL_RUNTIME_DIR="#{HOMEBREW_PREFIX}/share/ail/runtime"
    EOS
  end

  test do
    (testpath/"hello.ail").write <<~AIL
      fn main() -> i64 {
          println("hello homebrew");
          return 0;
      }
    AIL
    ENV["AIL_RUNTIME_DIR"] = "#{share}/ail/runtime"
    assert_match "ok", shell_output("#{bin}/ailc-rs check --compact-json #{testpath}/hello.ail")
    system "#{bin}/ailc-rs", "build", "#{testpath}/hello.ail", "-o", "#{testpath}/hello"
    assert_match "hello homebrew", shell_output("#{testpath}/hello")
  end
end
