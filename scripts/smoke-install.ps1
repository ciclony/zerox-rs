# Teste ponta a ponta do app Tauri em um HOME falso:
# instala o prompt no Codex, confere os arquivos e desinstala, exigindo
# restauração byte-a-byte de AGENTS.md e config.toml.
#
# Uso: powershell -ExecutionPolicy Bypass -File scripts\smoke-install.ps1

$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

$root = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $root 'target\release\zx-app.exe'
if (-not (Test-Path $exe)) { throw "binário não encontrado: $exe" }

$port = 9334
$sandbox = Join-Path $env:TEMP 'zx-sandbox'
Remove-Item $sandbox -Recurse -Force -ErrorAction SilentlyContinue

$fakeHome = Join-Path $sandbox 'home'
$fakeData = Join-Path $sandbox 'data'
$codexDir = Join-Path $fakeHome '.codex'
# O WebView2 precisa que o perfil falso tenha AppData\Local e AppData\Roaming
# para subir; sem eles a janela não abre (nem o CDP responde).
New-Item -ItemType Directory -Force -Path `
    $codexDir, `
    (Join-Path $fakeHome 'AppData\Local'), `
    (Join-Path $fakeHome 'AppData\Roaming'), `
    $fakeData | Out-Null

$utf8 = [Text.UTF8Encoding]::new($false)
$agents = Join-Path $codexDir 'AGENTS.md'
$config = Join-Path $codexDir 'config.toml'
[IO.File]::WriteAllText($agents, "conteudo original do usuario`nlinha dois`n", $utf8)
[IO.File]::WriteAllText($config, "model = `"gpt-5`"`n", $utf8)
$originalAgents = [IO.File]::ReadAllBytes($agents)
$originalConfig = [IO.File]::ReadAllBytes($config)

$saved = @{
    USERPROFILE = $env:USERPROFILE
    HOME = $env:HOME
    ZEROX_DATA_DIR = $env:ZEROX_DATA_DIR
}
$env:USERPROFILE = $fakeHome
$env:HOME = $fakeHome
# Não mexa em LOCALAPPDATA/APPDATA: o WebView2 usa esses caminhos para o
# próprio perfil e falha ao abrir sem eles. O app isola o estado por
# ZEROX_DATA_DIR.
$env:ZEROX_DATA_DIR = $fakeData
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$port"

$app = $null
$ws = $null

function Wait-AppPage {
    param([int]$Port, [int]$TimeoutSeconds = 30)
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    while ((Get-Date) -lt $deadline) {
        try {
            $targets = Invoke-RestMethod -Uri "http://127.0.0.1:$Port/json/list" -TimeoutSec 2
            $page = $targets | Where-Object {
                $_.type -eq 'page' -and ($_.url -like '*tauri.localhost*' -or $_.title -eq 'ZERO-X')
            } | Select-Object -First 1
            if ($page) { return $page }
        } catch {
            # WebView2 ainda subindo
        }
        Start-Sleep -Milliseconds 400
    }
    throw 'página do app não apareceu'
}

function Invoke-Eval {
    param($Socket, [string]$Expression, [int]$Id)
    $payload = @{
        id = $Id
        method = 'Runtime.evaluate'
        params = @{
            expression = $Expression
            awaitPromise = $true
            returnByValue = $true
            timeout = 60000
        }
    } | ConvertTo-Json -Depth 6 -Compress
    $bytes = [Text.Encoding]::UTF8.GetBytes($payload)
    $null = $Socket.SendAsync(
        [ArraySegment[byte]]::new($bytes),
        [System.Net.WebSockets.WebSocketMessageType]::Text,
        $true,
        [Threading.CancellationToken]::None
    ).GetAwaiter().GetResult()

    while ($true) {
        $buffer = New-Object byte[] 131072
        $sb = [Text.StringBuilder]::new()
        do {
            $res = $Socket.ReceiveAsync(
                [ArraySegment[byte]]::new($buffer),
                [Threading.CancellationToken]::None
            ).GetAwaiter().GetResult()
            [void]$sb.Append([Text.Encoding]::UTF8.GetString($buffer, 0, $res.Count))
        } while (-not $res.EndOfMessage)

        $reply = $sb.ToString() | ConvertFrom-Json
        if ($reply.id -ne $Id) { continue }
        if ($reply.error) { throw "CDP: $($reply.error | ConvertTo-Json -Compress)" }
        $result = $reply.result.result
        if ($result.exceptionDetails) {
            throw "JS: $($result.exceptionDetails.text)"
        }
        return $result.value
    }
}

try {
    $app = Start-Process -FilePath $exe -PassThru
    $page = Wait-AppPage -Port $port
    Write-Host "app: $($page.url)"

    $ws = [System.Net.WebSockets.ClientWebSocket]::new()
    $null = $ws.ConnectAsync(
        [Uri]$page.webSocketDebuggerUrl,
        [Threading.CancellationToken]::None
    ).GetAwaiter().GetResult()

    $install = Invoke-Eval -Socket $ws -Id 1 -Expression @'
(async () => {
  try {
    const r = await window.__TAURI__.core.invoke('install_target', { target: 'codex', mode: 'targeted' });
    return JSON.stringify({ ok: true, result: r });
  } catch (e) {
    return JSON.stringify({ ok: false, error: String(e) });
  }
})()
'@
    $install = $install | ConvertFrom-Json
    if (-not $install.ok) { throw "install falhou: $($install.error)" }
    if (-not $install.result.verified) { throw "install não verificou: $($install.result.verify_note)" }
    Write-Host "install: $($install.result.op), journal $($install.result.journal)"

    $agentsText = [IO.File]::ReadAllText($agents, $utf8)
    if ($agentsText -notmatch 'ZERO-X') { throw 'AGENTS.md não recebeu o bloco' }
    $configText = [IO.File]::ReadAllText($config, $utf8)
    if ($configText -notmatch 'model_instructions_file') {
        throw 'config.toml não recebeu model_instructions_file'
    }
    $stateFile = Join-Path $codexDir 'managed-prompts\install-state.json'
    if (-not (Test-Path $stateFile)) { throw 'install-state.json não foi gravado' }
    Write-Host 'install: arquivos e estado OK'

    $uninstall = Invoke-Eval -Socket $ws -Id 2 -Expression @'
(async () => {
  try {
    const r = await window.__TAURI__.core.invoke('uninstall_target', { target: 'codex' });
    return JSON.stringify({ ok: true, result: r });
  } catch (e) {
    return JSON.stringify({ ok: false, error: String(e) });
  }
})()
'@
    $uninstall = $uninstall | ConvertFrom-Json
    if (-not $uninstall.ok) { throw "uninstall falhou: $($uninstall.error)" }
    Write-Host "uninstall: $($uninstall.result.op), journal $($uninstall.result.journal)"

    $afterAgents = [IO.File]::ReadAllBytes($agents)
    $afterConfig = [IO.File]::ReadAllBytes($config)
    $agentsEqual = [Convert]::ToBase64String($originalAgents) -eq [Convert]::ToBase64String($afterAgents)
    $configEqual = [Convert]::ToBase64String($originalConfig) -eq [Convert]::ToBase64String($afterConfig)
    if (-not $agentsEqual) {
        Write-Host '--- AGENTS.md após desinstalar ---'
        Write-Host ([IO.File]::ReadAllText($agents, $utf8))
        throw 'AGENTS.md não voltou ao original'
    }
    if (-not $configEqual) {
        Write-Host '--- config.toml após desinstalar ---'
        Write-Host ([IO.File]::ReadAllText($config, $utf8))
        throw 'config.toml não voltou ao original'
    }
    Write-Host 'uninstall: AGENTS.md e config.toml restaurados byte-a-byte'
    Write-Host 'OK: ciclo completo pelo app Tauri.'
}
finally {
    if ($ws) { $ws.Dispose() }
    Remove-Item Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS -ErrorAction SilentlyContinue
    foreach ($key in $saved.Keys) {
        if ($null -eq $saved[$key]) {
            Remove-Item "Env:$key" -ErrorAction SilentlyContinue
        } else {
            Set-Item "Env:$key" $saved[$key]
        }
    }
    if ($app -and -not $app.HasExited) {
        $app.CloseMainWindow() | Out-Null
        Start-Sleep -Seconds 2
        $app.Refresh()
        if (-not $app.HasExited) { $app.Kill() }
    }
    Remove-Item $sandbox -Recurse -Force -ErrorAction SilentlyContinue
}
