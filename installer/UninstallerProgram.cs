using System;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using Microsoft.Win32;

[assembly: AssemblyTitle("Удаление VK Музыки")]
[assembly: AssemblyDescription("Современный лаунчер удаления приложения VK Музыка для Windows 10/11")]
[assembly: AssemblyCompany("VK Music Desktop")]
[assembly: AssemblyProduct("VK Музыка")]
[assembly: AssemblyVersion("1.1.0.0")]
[assembly: AssemblyFileVersion("1.1.0.0")]

namespace VKMusicUninstaller
{
    internal static class Program
    {
        [DllImport("user32.dll")]
        private static extern bool SetProcessDPIAware();

        public const string UninstallRegKey = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\VKMusicDesktop";

        [STAThread]
        private static int Main(string[] args)
        {
            try { SetProcessDPIAware(); } catch { }
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);

            bool silent = false;
            bool fromTemp = false;
            string targetDir = Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location);

            foreach (string a in args)
            {
                if (a.Equals("--silent", StringComparison.OrdinalIgnoreCase) || a.Equals("/S", StringComparison.OrdinalIgnoreCase))
                    silent = true;
                else if (a.Equals("--from-temp", StringComparison.OrdinalIgnoreCase))
                    fromTemp = true;
                else if (a.StartsWith("--dir=", StringComparison.OrdinalIgnoreCase))
                    targetDir = a.Substring(6).Trim('"');
            }

            // Автоматический запуск из %TEMP%, чтобы лаунчер удаления мог полностью удалить папку установки без блокировки файла!
            string tempDir = Path.GetTempPath().TrimEnd('\\');
            if (!fromTemp && !targetDir.StartsWith(tempDir, StringComparison.OrdinalIgnoreCase))
            {
                try
                {
                    string selfPath = Assembly.GetExecutingAssembly().Location;
                    string tempCopy = Path.Combine(Path.GetTempPath(), "VKMusic-Uninstaller-" + Guid.NewGuid().ToString("N").Substring(0, 8) + ".exe");
                    File.Copy(selfPath, tempCopy, true);
                    string launchArgs = "--from-temp --dir=\"" + targetDir + "\"" + (silent ? " --silent" : "");
                    Process.Start(new ProcessStartInfo(tempCopy, launchArgs) { UseShellExecute = false });
                    return 0;
                }
                catch { }
            }

            if (silent)
            {
                UninstallEngine.RunUninstall(targetDir, true, false, null);
                UninstallEngine.SelfDeleteIfTemp();
                return 0;
            }

            Application.Run(new ModernUninstallForm(targetDir));
            UninstallEngine.SelfDeleteIfTemp();
            return 0;
        }
    }

    internal static class UninstallEngine
    {
        public static void RunUninstall(string targetDir, bool clearCache, bool removeAccountSession, Action<int, string> onProgress)
        {
            if (onProgress != null) onProgress(12, "Завершение фоновых процессов VK Музыки...");
            try
            {
                foreach (Process p in Process.GetProcessesByName("VK Music"))
                {
                    try
                    {
                        p.Kill();
                        p.WaitForExit(3500);
                    }
                    catch { }
                }
                Thread.Sleep(250);
            }
            catch { }

            if (onProgress != null) onProgress(36, "Удаление ярлыков Рабочего стола и меню «Пуск»...");
            try
            {
                string desktopLnk = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), "VK Музыка.lnk");
                string startLnk = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), "VK Музыка.lnk");
                if (File.Exists(desktopLnk)) File.Delete(desktopLnk);
                if (File.Exists(startLnk)) File.Delete(startLnk);
            }
            catch { }

            if (onProgress != null) onProgress(55, "Очистка системного реестра Windows...");
            try
            {
                Registry.CurrentUser.DeleteSubKeyTree(Program.UninstallRegKey, false);
            }
            catch { }

            string appDataRoot = Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ApplicationData), "VKMusicDesktop");
            if (removeAccountSession)
            {
                if (onProgress != null) onProgress(72, "Удаление данных профиля, кук и кэша...");
                try
                {
                    if (Directory.Exists(appDataRoot)) Directory.Delete(appDataRoot, true);
                }
                catch { }
            }
            else if (clearCache && Directory.Exists(appDataRoot))
            {
                if (onProgress != null) onProgress(72, "Очистка кэша треков и обложек (сессия сохранена)...");
                string[] cacheSubDirs = new[]
                {
                    Path.Combine(appDataRoot, "turbo-cache"),
                    Path.Combine(appDataRoot, "updates"),
                    Path.Combine(appDataRoot, "Cache"),
                    Path.Combine(appDataRoot, "Code Cache"),
                    Path.Combine(appDataRoot, "GPUCache"),
                    Path.Combine(appDataRoot, "session", "Cache"),
                    Path.Combine(appDataRoot, "session", "Code Cache"),
                    Path.Combine(appDataRoot, "session", "GPUCache")
                };
                foreach (string cd in cacheSubDirs)
                {
                    try { if (Directory.Exists(cd)) Directory.Delete(cd, true); } catch { }
                }
            }

            if (onProgress != null) onProgress(88, "Удаление файлов программы...");
            for (int attempt = 0; attempt < 10; attempt++)
            {
                try
                {
                    if (!string.IsNullOrWhiteSpace(targetDir) && Directory.Exists(targetDir))
                    {
                        Directory.Delete(targetDir, true);
                    }
                    break;
                }
                catch
                {
                    Thread.Sleep(320);
                }
            }

            if (onProgress != null) onProgress(100, "Удаление успешно завершено!");
        }

        public static void SelfDeleteIfTemp()
        {
            try
            {
                string me = Assembly.GetExecutingAssembly().Location;
                if (me.StartsWith(Path.GetTempPath(), StringComparison.OrdinalIgnoreCase))
                {
                    Process.Start(new ProcessStartInfo("cmd.exe", "/C ping 127.0.0.1 -n 2 > nul & del /F /Q \"" + me + "\"")
                    {
                        CreateNoWindow = true,
                        UseShellExecute = false,
                        WindowStyle = ProcessWindowStyle.Hidden
                    });
                }
            }
            catch { }
        }
    }

    internal sealed class ModernUninstallForm : Form
    {
        [DllImport("dwmapi.dll")]
        private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int attrValue, int attrSize);

        [DllImport("user32.dll")]
        private static extern bool ReleaseCapture();

        [DllImport("user32.dll")]
        private static extern IntPtr SendMessage(IntPtr hWnd, int Msg, int wParam, int lParam);

        private readonly string _targetDir;
        private bool _chkClearCache = true;
        private bool _chkRemoveAccount = false;

        private enum State { Confirm, Removing, Completed }
        private State _state = State.Confirm;
        private int _progress = 0;
        private string _statusText = "";

        private readonly Rectangle _closeRect = new Rectangle(476, 12, 32, 28);
        private readonly Rectangle _chkCacheRect = new Rectangle(34, 168, 452, 30);
        private readonly Rectangle _chkAccRect = new Rectangle(34, 206, 452, 30);
        private readonly Rectangle _cancelBtnRect = new Rectangle(34, 294, 150, 44);
        private readonly Rectangle _removeBtnRect = new Rectangle(198, 294, 288, 44);
        private readonly Rectangle _finishBtnRect = new Rectangle(34, 294, 452, 44);

        private bool _hoverClose;
        private bool _hoverCancel;
        private bool _hoverRemove;

        public ModernUninstallForm(string targetDir)
        {
            _targetDir = targetDir;
            Text = "Удаление VK Музыки";
            FormBorderStyle = FormBorderStyle.None;
            StartPosition = FormStartPosition.CenterScreen;
            ClientSize = new Size(520, 368);
            BackColor = Color.FromArgb(10, 10, 15);
            ForeColor = Color.FromArgb(244, 244, 246);
            DoubleBuffered = true;
            Font = new Font("Segoe UI", 9.5f);

            try
            {
                Icon ic = Icon.ExtractAssociatedIcon(Assembly.GetExecutingAssembly().Location);
                if (ic != null) Icon = ic;
            }
            catch { }
        }

        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            try
            {
                if (Environment.OSVersion.Version.Build >= 22000)
                {
                    int cornerPref = 2; // Windows 11 DWMWCP_ROUND
                    DwmSetWindowAttribute(Handle, 33, ref cornerPref, sizeof(int));
                }
            }
            catch { }
        }

        protected override void OnMouseDown(MouseEventArgs e)
        {
            base.OnMouseDown(e);
            if (e.Button == MouseButtons.Left && e.Y <= 46 && !_closeRect.Contains(e.Location))
            {
                ReleaseCapture();
                SendMessage(Handle, 0xA1, 0x2, 0);
                return;
            }
            if (e.Button != MouseButtons.Left) return;

            if (_closeRect.Contains(e.Location) && _state != State.Removing)
            {
                Close();
                return;
            }

            if (_state == State.Confirm)
            {
                if (_chkCacheRect.Contains(e.Location)) { _chkClearCache = !_chkClearCache; Invalidate(); return; }
                if (_chkAccRect.Contains(e.Location)) { _chkRemoveAccount = !_chkRemoveAccount; Invalidate(); return; }
                if (_cancelBtnRect.Contains(e.Location)) { Close(); return; }
                if (_removeBtnRect.Contains(e.Location)) { StartRemovalAsync(); return; }
            }
            else if (_state == State.Completed && _finishBtnRect.Contains(e.Location))
            {
                Close();
            }
        }

        protected override void OnMouseMove(MouseEventArgs e)
        {
            base.OnMouseMove(e);
            bool hc = _closeRect.Contains(e.Location);
            bool hcan = _state == State.Confirm && _cancelBtnRect.Contains(e.Location);
            bool hrem = (_state == State.Confirm && _removeBtnRect.Contains(e.Location)) || (_state == State.Completed && _finishBtnRect.Contains(e.Location));

            if (hc != _hoverClose || hcan != _hoverCancel || hrem != _hoverRemove)
            {
                _hoverClose = hc;
                _hoverCancel = hcan;
                _hoverRemove = hrem;
                Invalidate();
            }

            bool hand = hc || hcan || hrem || (_state == State.Confirm && (_chkCacheRect.Contains(e.Location) || _chkAccRect.Contains(e.Location)));
            Cursor = hand ? Cursors.Hand : Cursors.Default;
        }

        private async void StartRemovalAsync()
        {
            _state = State.Removing;
            _progress = 8;
            _statusText = "Подготовка к удалению...";
            Invalidate();

            string dir = _targetDir;
            bool clrCache = _chkClearCache;
            bool remAcc = _chkRemoveAccount;

            await Task.Run(() =>
            {
                UninstallEngine.RunUninstall(dir, clrCache, remAcc, (pct, msg) =>
                {
                    BeginInvoke((Action)(() =>
                    {
                        _progress = pct;
                        _statusText = msg;
                        Invalidate();
                    }));
                });
            });

            _state = State.Completed;
            _progress = 100;
            Invalidate();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            Graphics g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.ClearTypeGridFit;

            // Мягкое фоновое свечение снизу
            using (GraphicsPath glow = new GraphicsPath())
            {
                glow.AddEllipse(-60, 220, 640, 260);
                using (PathGradientBrush pgb = new PathGradientBrush(glow))
                {
                    pgb.CenterColor = _state == State.Completed
                        ? Color.FromArgb(42, 0, 180, 130)
                        : Color.FromArgb(44, 225, 29, 95);
                    pgb.SurroundColors = new[] { Color.FromArgb(0, 10, 10, 15) };
                    g.FillPath(pgb, glow);
                }
            }

            using (Pen borderPen = new Pen(Color.FromArgb(42, 255, 255, 255), 1f))
            {
                g.DrawRectangle(borderPen, 0, 0, Width - 1, Height - 1);
            }

            if (_state != State.Removing)
            {
                if (_hoverClose)
                {
                    using (GraphicsPath cp = RoundRect(_closeRect, 7))
                    using (SolidBrush sb = new SolidBrush(Color.FromArgb(225, 29, 72)))
                        g.FillPath(sb, cp);
                }
                DrawCentered(g, "✕", _closeRect, new Font("Segoe UI", 10f), _hoverClose ? Color.White : Color.FromArgb(150, 150, 165));
            }

            // Иконка ВК Музыки
            Rectangle logoRect = new Rectangle(34, 34, 52, 52);
            using (GraphicsPath lp = RoundRect(logoRect, 14))
            using (LinearGradientBrush lgb = new LinearGradientBrush(logoRect, Color.FromArgb(0, 119, 255), Color.FromArgb(255, 42, 138), 45f))
            {
                ColorBlend cb = new ColorBlend
                {
                    Positions = new[] { 0f, 0.52f, 1f },
                    Colors = new[] { Color.FromArgb(0, 119, 255), Color.FromArgb(143, 43, 255), Color.FromArgb(255, 42, 138) }
                };
                lgb.InterpolationColors = cb;
                g.FillPath(lgb, lp);
            }
            int[] bhArr = { 11, 22, 29, 20, 11 };
            for (int i = 0; i < 5; i++)
            {
                int bh = bhArr[i];
                int bx = logoRect.X + 12 + i * 6;
                int by = logoRect.Y + (52 - bh) / 2;
                using (GraphicsPath bp = RoundRect(new Rectangle(bx, by, 4, bh), 2))
                using (SolidBrush wb = new SolidBrush(Color.White))
                    g.FillPath(wb, bp);
            }

            using (Font tf = new Font("Segoe UI", 15.5f, FontStyle.Bold))
            using (SolidBrush wb = new SolidBrush(Color.White))
                g.DrawString("Удаление VK Музыки", tf, wb, 100, 34);

            using (Font sf = new Font("Segoe UI", 9.5f))
            using (SolidBrush gb = new SolidBrush(Color.FromArgb(155, 155, 172)))
                g.DrawString("Чистое удаление приложения из системы Windows", sf, gb, 102, 64);

            if (_state == State.Confirm)
            {
                using (Font qf = new Font("Segoe UI", 10f))
                using (SolidBrush qb = new SolidBrush(Color.FromArgb(220, 220, 232)))
                    g.DrawString("Выберите параметры удаления перед продолжением:", qf, qb, 34, 124);

                DrawCheckbox(g, _chkCacheRect, _chkClearCache, "Очистить локальный кэш треков, обложек и баннеров");
                DrawCheckbox(g, _chkAccRect, _chkRemoveAccount, "Также удалить сохранённый вход в аккаунт ВКонтакте");

                // Кнопка Отмена
                using (GraphicsPath cp = RoundRect(_cancelBtnRect, 10))
                using (SolidBrush cb = new SolidBrush(_hoverCancel ? Color.FromArgb(34, 34, 46) : Color.FromArgb(22, 22, 30)))
                using (Pen cpen = new Pen(Color.FromArgb(50, 255, 255, 255)))
                {
                    g.FillPath(cb, cp);
                    g.DrawPath(cpen, cp);
                }
                DrawCentered(g, "Отмена", _cancelBtnRect, new Font("Segoe UI", 10f, FontStyle.Bold), Color.FromArgb(220, 220, 232));

                // Кнопка Удалить приложение
                using (GraphicsPath rp = RoundRect(_removeBtnRect, 10))
                using (LinearGradientBrush lgb = new LinearGradientBrush(_removeBtnRect,
                    _hoverRemove ? Color.FromArgb(244, 63, 94) : Color.FromArgb(225, 29, 72),
                    _hoverRemove ? Color.FromArgb(190, 24, 93) : Color.FromArgb(159, 18, 57), 0f))
                {
                    g.FillPath(lgb, rp);
                }
                DrawCentered(g, "Удалить VK Музыку", _removeBtnRect, new Font("Segoe UI", 10.5f, FontStyle.Bold), Color.White);
            }
            else if (_state == State.Removing)
            {
                using (Font stf = new Font("Segoe UI", 11f, FontStyle.Bold))
                using (SolidBrush wb = new SolidBrush(Color.White))
                    g.DrawString("Выполняется удаление...", stf, wb, 34, 156);

                using (Font df = new Font("Segoe UI", 9.5f))
                using (SolidBrush gb = new SolidBrush(Color.FromArgb(165, 165, 182)))
                    g.DrawString(_statusText, df, gb, 34, 184);

                Rectangle rail = new Rectangle(34, 218, 452, 12);
                using (GraphicsPath rp = RoundRect(rail, 6))
                using (SolidBrush rb = new SolidBrush(Color.FromArgb(26, 26, 36)))
                    g.FillPath(rb, rp);

                int fw = Math.Max(14, (int)Math.Round(452.0 * _progress / 100.0));
                Rectangle fill = new Rectangle(34, 218, fw, 12);
                using (GraphicsPath fp = RoundRect(fill, 6))
                using (LinearGradientBrush lgb = new LinearGradientBrush(rail, Color.FromArgb(244, 63, 94), Color.FromArgb(143, 43, 255), 0f))
                    g.FillPath(lgb, fp);
            }
            else if (_state == State.Completed)
            {
                Rectangle card = new Rectangle(34, 138, 452, 116);
                using (GraphicsPath cp = RoundRect(card, 14))
                using (SolidBrush cb = new SolidBrush(Color.FromArgb(16, 22, 28)))
                using (Pen cpen = new Pen(Color.FromArgb(75, 52, 211, 153)))
                {
                    g.FillPath(cb, cp);
                    g.DrawPath(cpen, cp);
                }

                using (Font okf = new Font("Segoe UI", 13f, FontStyle.Bold))
                using (SolidBrush wb = new SolidBrush(Color.White))
                    g.DrawString("✓ Приложение успешно удалено", okf, wb, 52, 160);

                using (Font inf = new Font("Segoe UI", 9.5f))
                using (SolidBrush gb = new SolidBrush(Color.FromArgb(170, 170, 186)))
                    g.DrawString("Все компоненты программы, ярлыки и системные записи\nаккуратно удалены с вашего компьютера.", inf, gb, 52, 194);

                using (GraphicsPath fp = RoundRect(_finishBtnRect, 10))
                using (LinearGradientBrush lgb = new LinearGradientBrush(_finishBtnRect, Color.FromArgb(0, 119, 255), Color.FromArgb(143, 43, 255), 0f))
                    g.FillPath(lgb, fp);
                DrawCentered(g, "Завершить", _finishBtnRect, new Font("Segoe UI", 10.5f, FontStyle.Bold), Color.White);
            }
        }

        private static void DrawCheckbox(Graphics g, Rectangle row, bool isChecked, string label)
        {
            Rectangle box = new Rectangle(row.X, row.Y + 5, 20, 20);
            using (GraphicsPath bp = RoundRect(box, 6))
            {
                if (isChecked)
                {
                    using (LinearGradientBrush lgb = new LinearGradientBrush(box, Color.FromArgb(225, 29, 72), Color.FromArgb(143, 43, 255), 45f))
                        g.FillPath(lgb, bp);
                    using (Pen pen = new Pen(Color.White, 2.1f) { StartCap = LineCap.Round, EndCap = LineCap.Round })
                    {
                        g.DrawLines(pen, new[]
                        {
                            new Point(box.X + 5, box.Y + 10),
                            new Point(box.X + 9, box.Y + 14),
                            new Point(box.X + 15, box.Y + 6)
                        });
                    }
                }
                else
                {
                    using (SolidBrush sb = new SolidBrush(Color.FromArgb(22, 22, 30)))
                    using (Pen pen = new Pen(Color.FromArgb(65, 255, 255, 255)))
                    {
                        g.FillPath(sb, bp);
                        g.DrawPath(pen, bp);
                    }
                }
            }
            using (Font f = new Font("Segoe UI", 9.5f))
            using (SolidBrush tb = new SolidBrush(Color.FromArgb(228, 228, 238)))
                g.DrawString(label, f, tb, row.X + 30, row.Y + 5);
        }

        private static void DrawCentered(Graphics g, string text, Rectangle rect, Font font, Color color)
        {
            using (font)
            using (SolidBrush b = new SolidBrush(color))
            {
                StringFormat sf = new StringFormat { Alignment = StringAlignment.Center, LineAlignment = StringAlignment.Center };
                g.DrawString(text, font, b, rect, sf);
            }
        }

        private static GraphicsPath RoundRect(Rectangle r, int radius)
        {
            int d = radius * 2;
            GraphicsPath gp = new GraphicsPath();
            gp.AddArc(r.X, r.Y, d, d, 180, 90);
            gp.AddArc(r.Right - d, r.Y, d, d, 270, 90);
            gp.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
            gp.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
            gp.CloseFigure();
            return gp;
        }
    }
}
