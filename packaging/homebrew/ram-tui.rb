# Homebrew formula 範本。發版時複製到 tap repo 的 Formula/ram-tui.rb，
# 把 url 換成 GitHub release 上的 tarball，sha256 換成 `npm run release` 印出的值。
class RamTui < Formula
  desc "依 app 分組看 RAM 用量、標出可釋放的行程，並在終端機上處理"
  homepage "https://github.com/akccakcctw/ram-tui"
  url "https://github.com/akccakcctw/ram-tui/releases/download/v0.1.0/ram-tui-0.1.0.tar.gz"
  sha256 "e90bb58a9135b1bbfbc9a092dc8b30e325408e2ef6bf50c6f485812abfa331ea"
  license "MIT"

  depends_on :macos
  depends_on "node"

  def install
    libexec.install "bin/ram-tui"
    (bin/"ram-tui").write <<~SH
      #!/bin/sh
      exec "#{formula_opt_bin("node")}/node" "#{libexec}/ram-tui" "$@"
    SH
  end

  test do
    assert_match "ram-tui", shell_output("#{bin}/ram-tui --help")
    # pid 1 一律拒絕，結束碼 2
    shell_output("#{bin}/ram-tui kill 1 2>&1", 2)
  end
end
