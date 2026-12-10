# Gera as capturas usadas no README a partir do app real.
#
# Sobe `zx-app.exe` com o CDP do WebView2 ligado, troca de página e de tema via
# DOM e salva os PNGs em `docs/screenshots/`. Não é mockup: é o app rodando,
# com os alvos que existirem nesta máquina.
#
# Uso:  powershell -ExecutionPolicy Bypass -File scripts\capture-screenshots.ps1
# Requer: cargo build --release -p zx-app  (e o WebView2, que já vem no Windows 11)

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$root = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $root 'target\release\zx-app.exe'
$outDir = Join-Path $root 'docs\screenshots'
if (-not (Test-Path $exe)) {
    throw "binário não encontrado: $exe (rode cargo build --release -p zx-app)"
}
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

$port = 9341
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$port"
$app = Start-Process -FilePath $exe -PassThru
$ws = $null

function Receive-Reply {
    param($Socket, [int]$Id)
    while ($true) {
        $buffer = New-Object byte[] 524288
        $sb = [Text.StringBuilder]::new()
        do {
            $res = $Socket.ReceiveAsync(
                [ArraySegment[byte]]::new($buffer),
                [Threading.CancellationToken]::None
            ).GetAwaiter().GetResult()
            [void]$sb.Append([Text.Encoding]::UTF8.GetString($buffer, 0, $res.Count))
        } while (-not $res.EndOfMessage)
        $reply = $sb.ToString() | ConvertFrom-Json
        if ($reply.id -eq $Id) { return $reply }
    }
}

function Send-Method {
    param($Socket, [string]$Method, $Params, [int]$Id)
    $payload = @{ id = $Id; method = $Method; params = $Params } |
        ConvertTo-Json -Depth 8 -Compress
    $bytes = [Text.Encoding]::UTF8.GetBytes($payload)
    $null = $Socket.SendAsync(
        [ArraySegment[byte]]::new($bytes),
        [System.Net.WebSockets.WebSocketMessageType]::Text,
        $true,
        [Threading.CancellationToken]::None
    ).GetAwaiter().GetResult()
    Receive-Reply -Socket $Socket -Id $Id
}

function Invoke-Eval {
    param($Socket, [string]$Script, [int]$Id)
    $reply = Send-Method -Socket $Socket -Method 'Runtime.evaluate' -Id $Id -Params @{
        expression    = $Script
        awaitPromise  = $true
        returnByValue = $true
    }
    if ($reply.result.exceptionDetails) { throw "JS: $($reply.result.exceptionDetails.text)" }
    $reply.result.result.value
}

function Save-Shot {
    param($Socket, [string]$Name, [int]$Id)
    $path = Join-Path $outDir $Name
    $reply = Send-Method -Socket $Socket -Method 'Page.captureScreenshot' -Id $Id -Params @{
        format = 'png'
    }
    if ($reply.error) { throw "screenshot: $($reply.error | ConvertTo-Json -Compress)" }
    [IO.File]::WriteAllBytes($path, [Convert]::FromBase64String($reply.result.data))
    Write-Host ("  {0}  {1:N0} bytes" -f $Name, (Get-Item $path).Length)
}

try {
    $deadline = (Get-Date).AddSeconds(30)
    $page = $null
    while ((Get-Date) -lt $deadline) {
        try {
            $targets = Invoke-RestMethod -Uri "http://127.0.0.1:$port/json/list" -TimeoutSec 2
            $page = $targets | Where-Object {
                $_.type -eq 'page' -and ($_.url -like '*tauri.localhost*' -or $_.title -eq 'ZERO-X')
            } | Select-Object -First 1
            if ($page) { break }
        } catch {
            # WebView2 ainda subindo
        }
        Start-Sleep -Milliseconds 400
    }
    if (-not $page) { throw 'página do app não apareceu' }

    $ws = [System.Net.WebSockets.ClientWebSocket]::new()
    $null = $ws.ConnectAsync(
        [Uri]$page.webSocketDebuggerUrl,
        [Threading.CancellationToken]::None
    ).GetAwaiter().GetResult()

    $cards = Invoke-Eval -Socket $ws -Id 1 -Script @'
(async () => {
  for (let i = 0; i < 100; i++) {
    if (document.querySelectorAll('.target-card').length > 0) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  document.querySelectorAll('.toast').forEach((t) => t.remove());
  const s = document.createElement('style');
  s.textContent = '*,*::before,*::after{animation:none!important;transition:none!important}';
  document.head.appendChild(s);
  return document.querySelectorAll('.target-card').length;
})()
'@
    Write-Host "alvos na tela: $cards"

    # Janela mais alta que a real para caber a grade 3x3 inteira na captura.
    $null = Send-Method -Socket $ws -Method 'Emulation.setDeviceMetricsOverride' -Id 2 -Params @{
        width = 1240; height = 1005; deviceScaleFactor = 1; mobile = $false
    }
    $null = Invoke-Eval -Socket $ws -Id 3 -Script "applyTheme('dark'); showPage('targets'); document.querySelectorAll('.toast').forEach(t=>t.remove()); true"
    Start-Sleep -Milliseconds 800
    Save-Shot -Socket $ws -Name 'alvos.png' -Id 4

    $null = Invoke-Eval -Socket $ws -Id 5 -Script "applyTheme('light'); showPage('targets'); document.querySelectorAll('.toast').forEach(t=>t.remove()); true"
    Start-Sleep -Milliseconds 800
    Save-Shot -Socket $ws -Name 'alvos-claro.png' -Id 6

    $null = Send-Method -Socket $ws -Method 'Emulation.clearDeviceMetricsOverride' -Id 7 -Params @{}

    $null = Invoke-Eval -Socket $ws -Id 8 -Script "applyTheme('dark'); showPage('memory'); true"
    Start-Sleep -Milliseconds 700
    Save-Shot -Socket $ws -Name 'memoria.png' -Id 9

    $null = Invoke-Eval -Socket $ws -Id 10 -Script "showPage('about'); true"
    Start-Sleep -Milliseconds 700
    Save-Shot -Socket $ws -Name 'sobre.png' -Id 11

    Write-Host "OK: capturas em $outDir"
}
finally {
    if ($ws) { $ws.Dispose() }
    Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
    if ($app -and -not $app.HasExited) {
        $app.CloseMainWindow() | Out-Null
        Start-Sleep -Seconds 2
        $app.Refresh()
        if (-not $app.HasExited) { $app.Kill() }
    }
}
