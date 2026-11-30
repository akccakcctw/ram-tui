# Homebrew formula 範本。發版時複製到 tap repo 的 Formula/ram-tui.rb，
# 把 url 換成 GitHub release 上的 tarball，sha256 換成 `scripts/release.sh` 印出的值。
class RamTui < Formula
  desc "依 app 分組看 RAM 用量、標出可釋放的行程，並在終端機上處理"
  homepage "https://github.com/akccakcctw/ram-tui"
  url "https://github.com/akccakcctw/ram-tui/releases/download/v0.2.1/ram-tui-0.2.1.tar.gz"
  sha256 "88d27eaea0afb9ece3d546587e640fa44d7359bd578b14da6ce61741e6f13235"
  license "MIT"

  depends_on :macos

  def install
    bin.install "bin/ram-tui"
  end

  test do
    assert_match "ram-tui #{version}", shell_output("#{bin}/ram-tui --version")
    assert_match "ram-tui", shell_output("#{bin}/ram-tui --help")
    # pid 1 一律拒絕，結束碼 2
    shell_output("#{bin}/ram-tui kill 1 2>&1", 2)
  end
end
