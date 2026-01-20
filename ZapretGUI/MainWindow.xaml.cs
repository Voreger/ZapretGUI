using System;
using System.Diagnostics;
using System.IO;
using System.Windows;
using System.Windows.Controls;
using Microsoft.Win32;
using System.Windows.Forms; // для FolderBrowserDialog
using MessageBox = System.Windows.MessageBox; // чтобы убрать неоднозначность

namespace ZapretGUI
{
    public partial class MainWindow : Window
    {
        private string zapretFolderPath;

        public MainWindow()
        {
            InitializeComponent();

            DiagnosticsLog.TextChanged += DiagnosticsLog_TextChanged;
        }

        #region Выбор папки

        private void SelectZapretFolder_Click(object sender, RoutedEventArgs e)
        {
            using (var dialog = new FolderBrowserDialog())
            {
                dialog.Description = "Выберите папку с zapret";
                dialog.ShowNewFolderButton = false;
                if (dialog.ShowDialog() == System.Windows.Forms.DialogResult.OK)
                {
                    zapretFolderPath = dialog.SelectedPath;
                    ZapretPathTextBox.Text = zapretFolderPath;
                }
            }
        }

        #endregion

        #region Стратегии

        private void RunStrategy_Click(object sender, RoutedEventArgs e)
        {
            string strategy = (StrategyComboBox.SelectedItem as ComboBoxItem)?.Content.ToString();
            if (string.IsNullOrEmpty(strategy))
            {
                MessageBox.Show("Выберите стратегию!");
                return;
            }

            RunBatFile("general.bat", strategy);
            StrategyStatusIndicator.Fill = System.Windows.Media.Brushes.Green;
            StrategyStatusText.Text = "Запущено вручную: " + strategy;
        }

        private void InstallService_Click(object sender, RoutedEventArgs e)
        {
            RunBatFile("service.bat", "Install Service");
            MessageBox.Show("Автозапуск установлен");
        }

        private void RemoveService_Click(object sender, RoutedEventArgs e)
        {
            RunBatFile("service.bat", "Remove Services");
            MessageBox.Show("Автозапуск удалён");
        }

        private void CheckStatus_Click(object sender, RoutedEventArgs e)
        {
            RunBatFile("service.bat", "Check Status");
            StrategyStatusIndicator.Fill = System.Windows.Media.Brushes.Orange;
            StrategyStatusText.Text = "Статус проверен";
        }

        #endregion

        #region Фильтры

        private void ToggleGameFilter_Click(object sender, RoutedEventArgs e)
        {
            RunBatFile("service.bat", "Game Filter");
            GameFilterStatus.Text = "Переключено";
        }

        private void ToggleIPSetFilter_Click(object sender, RoutedEventArgs e)
        {
            RunBatFile("service.bat", "IPSet Filter");
            IPSetFilterStatus.Text = "Переключено";
        }

        #endregion

        #region Обновления

        private void ToggleAutoUpdate_Click(object sender, RoutedEventArgs e)
        {
            RunBatFile("service.bat", "Auto-Update Check");
            MessageBox.Show("Переключен Auto-Update");
        }

        private void UpdateIPSet_Click(object sender, RoutedEventArgs e)
        {
            RunBatFile("service.bat", "Update IPSet List");
            MessageBox.Show("IPSet List обновлён");
        }

        private void UpdateHosts_Click(object sender, RoutedEventArgs e)
        {
            RunBatFile("service.bat", "Update Hosts File");
            MessageBox.Show("Hosts File обновлён");
        }

        private void CheckForUpdates_Click(object sender, RoutedEventArgs e)
        {
            RunBatFile("service.bat", "Check for Updates");
            MessageBox.Show("Проверка обновлений завершена");
        }

        #endregion

        #region Диагностика

        private void RunDiagnostics_Click(object sender, RoutedEventArgs e)
        {
            string output = RunBatFileWithOutput("service.bat", "Run Diagnostics");
            DiagnosticsLog.Text = output;
        }

        private void RunTests_Click(object sender, RoutedEventArgs e)
        {
            string output = RunBatFileWithOutput("service.bat", "Run Tests");
            DiagnosticsLog.Text = output;
        }

        #endregion

        #region Вспомогательные методы

        private void RunBatFile(string fileName, string args)
        {
            if (!CheckZapretFolder()) return;

            try
            {
                ProcessStartInfo psi = new ProcessStartInfo
                {
                    FileName = Path.Combine(zapretFolderPath, fileName),
                    Arguments = args,
                    WorkingDirectory = zapretFolderPath,
                    UseShellExecute = true
                };
                Process.Start(psi);
            }
            catch (Exception ex)
            {
                MessageBox.Show("Ошибка при запуске: " + ex.Message);
            }
        }

        private string RunBatFileWithOutput(string fileName, string args)
        {
            if (!CheckZapretFolder()) return "Папка zapret не выбрана!";

            try
            {
                ProcessStartInfo psi = new ProcessStartInfo
                {
                    FileName = Path.Combine(zapretFolderPath, fileName),
                    Arguments = args,
                    WorkingDirectory = zapretFolderPath,
                    UseShellExecute = false,
                    RedirectStandardOutput = true,
                    CreateNoWindow = true
                };

                using (Process proc = Process.Start(psi))
                {
                    return proc.StandardOutput.ReadToEnd();
                }
            }
            catch (Exception ex)
            {
                return "Ошибка при запуске: " + ex.Message;
            }
        }

        private bool CheckZapretFolder()
        {
            if (string.IsNullOrEmpty(zapretFolderPath) || !Directory.Exists(zapretFolderPath))
            {
                MessageBox.Show("Выберите корректную папку Zapret!");
                return false;
            }
            return true;
        }

        private void DiagnosticsLog_TextChanged(object sender, TextChangedEventArgs e)
        {
            DiagnosticsLog.ScrollToEnd();
        }
        #endregion
    }

    
}
