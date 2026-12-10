# Smoke test de UI: sobe o app Tauri com o CDP do WebView2, espera os
# cartões de alvo aparecerem e lê o DOM real. Fecha o app no final.
#
# Uso:  powershell -ExecutionPolicy Bypass -File scripts\smoke-ui.ps1
# Requer o build release: cargo build --release -p zx-app

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$root = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $root 'target\release\zx-app.exe'
if (-not (Test-Path $exe)) {
    throw "binário não encontrado: $exe (rode cargo build --release -p zx-app)"
}

$port = 9333
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$port"
$app = Start-Process -FilePath $exe -PassThru

try {
    $deadline = (Get-Date).AddSeconds(30)
    $targets = $null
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
    if (-not $page) {
        if (-not $targets) { throw 'CDP do WebView2 não respondeu' }
        $page = $targets | Where-Object { $_.type -eq 'page' } | Select-Object -First 1
    }
    if (-not $page) { throw 'nenhuma página do app encontrada' }
    Write-Host "URL:   $($page.url)"
    Write-Host "Title: $($page.title)"

    $ws = [System.Net.WebSockets.ClientWebSocket]::new()
    $ct = [Threading.CancellationToken]::None
    $null = $ws.ConnectAsync([Uri]$page.webSocketDebuggerUrl, $ct).GetAwaiter().GetResult()

    $expr = @'
(async () => {
  for (let i = 0; i < 60; i++) {
    if (document.querySelectorAll('.target-card').length > 0) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  return JSON.stringify({
    title: document.title,
    tauri: !!window.__TAURI__,
    cards: document.querySelectorAll('.target-card').length,
    present: document.querySelector('#nav-count')?.textContent,
    theme: document.documentElement.dataset.theme,
    version: document.querySelector('#env-version')?.textContent
  });
})()
'@
    $payload = @{
        id = 1
        method = 'Runtime.evaluate'
        params = @{
            expression = $expr
            awaitPromise = $true
            returnByValue = $true
            timeout = 15000
        }
    } | ConvertTo-Json -Depth 6 -Compress

    $bytes = [Text.Encoding]::UTF8.GetBytes($payload)
    $null = $ws.SendAsync(
        [ArraySegment[byte]]::new($bytes),
        [System.Net.WebSockets.WebSocketMessageType]::Text,
        $true,
        $ct
    ).GetAwaiter().GetResult()

    $buffer = New-Object byte[] 65536
    $sb = [Text.StringBuilder]::new()
    do {
        $res = $ws.ReceiveAsync([ArraySegment[byte]]::new($buffer), $ct).GetAwaiter().GetResult()
        [void]$sb.Append([Text.Encoding]::UTF8.GetString($buffer, 0, $res.Count))
    } while (-not $res.EndOfMessage)

    $reply = $sb.ToString() | ConvertFrom-Json
    if ($reply.error) { throw "CDP: $($reply.error | ConvertTo-Json -Compress)" }
    $result = $reply.result.result.value | ConvertFrom-Json
    $result | ConvertTo-Json
    if (-not $result.tauri -or $result.cards -lt 1) {
        throw 'UI não carregou os alvos'
    }
    $ws.Dispose()
    Write-Host 'OK: UI carregou e falou com o backend.'
}
finally {
    Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
    if ($app -and -not $app.HasExited) {
        $app.CloseMainWindow() | Out-Null
        Start-Sleep -Seconds 2
        $app.Refresh()
        if (-not $app.HasExited) { $app.Kill() }
    }
}
