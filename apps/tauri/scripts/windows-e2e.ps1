# Instala o Kyrios de verdade e mede o que Linux e Wine não medem: serviço na
# sessão 0, permissões da pasta de dados, named pipe com outra conta e a janela.
#
#   pwsh scripts/windows-e2e.ps1 -Setup <...-setup.exe>
#
# SÓ em máquina descartável (o runner do Actions): cria contas, instala,
# desinstala e apaga %ProgramData%\KyriosChronos.
param([Parameter(Mandatory)][string]$Setup)

$ErrorActionPreference = 'Stop'
$PSNativeCommandUseErrorActionPreference = $false
[Console]::OutputEncoding = [Text.Encoding]::UTF8
if (-not $env:CI) { throw 'só em máquina descartável: defina CI=1 se for o caso' }

$App = "$env:ProgramFiles\KyriosChronos"
$Svc = "$App\kyrios-chronos-service.exe"
$Gui = "$App\KyriosChronos.exe"
$Data = "$env:ProgramData\KyriosChronos"
$Work = 'C:\kyrios-e2e'
$Shots = "$Work\telas"
$Cdp = "$PSScriptRoot\windows-e2e-cdp.mjs"
$script:fails = @()
$script:n = 0

function Section($t) { Write-Host "`n=== $t ===" -ForegroundColor Cyan }
function Check([string]$what, [bool]$ok, $detail = '') {
  $script:n++
  if ($ok) { Write-Host "  ok    $what" -ForegroundColor Green }
  else { $script:fails += $what; Write-Host "  FALHA $what" -ForegroundColor Red; if ("$detail") { Write-Host "        $detail" } }
}
# Um cenário que estoura conta como falha e não esconde os seguintes.
function Scenario([string]$name, [scriptblock]$body) {
  Section $name
  if ((SvcState) -eq 'Stopped') { Start-Svc }
  try { & $body } catch { Check "$name (erro)" $false "$_ $($_.ScriptStackTrace)" }
}
function Until([scriptblock]$cond, [int]$secs = 30) {
  for ($i = 0; $i -lt $secs * 2; $i++) { if (& $cond) { return $true }; Start-Sleep -Milliseconds 500 }
  return $false
}

# ── Quem roda ──
# (`cli` já é apelido de Clear-Item, e apelido vence função.)
function Kyr { $o = & $Svc cli @args 2>&1 | Out-String; [pscustomobject]@{ Code = $LASTEXITCODE; Text = $o.Trim() } }
$Me = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$Cred = @{}
function New-Account($name) {
  $pw = ([guid]::NewGuid().ToString('N').Substring(0, 20)) + 'aA1!'
  Write-Host "::add-mask::$pw"
  $sec = ConvertTo-SecureString $pw -AsPlainText -Force
  New-LocalUser $name -Password $sec -PasswordNeverExpires | Out-Null
  Add-LocalGroupMember -SID 'S-1-5-32-545' -Member $name -ErrorAction SilentlyContinue
  $Cred[$name] = [pscredential]::new("$env:COMPUTERNAME\$name", $sec)
}
function Sid($name) { (Get-LocalUser $name).SID.Value }
function Start-As($name, [string]$line, [hashtable]$vars = @{}) {
  $id = [guid]::NewGuid().ToString('N').Substring(0, 8)
  $cmd = "$Work\pub\$id.cmd"
  $set = ($vars.GetEnumerator() | ForEach-Object { "set `"$($_.Key)=$($_.Value)`"" }) -join "`r`n"
  "@echo off`r`nchcp 65001 >nul`r`n$set`r`n$line > `"$Work\pub\$id.out`" 2>&1`r`nexit /b %ERRORLEVEL%`r`n" | Set-Content -Encoding ascii $cmd
  # Ambiente da própria conta: herdado, o %LOCALAPPDATA% seria o de quem chama.
  $p = Start-Process cmd.exe "/c `"$cmd`"" -Credential $Cred[$name] -LoadUserProfile -UseNewEnvironment -WorkingDirectory "$Work\pub" -WindowStyle Hidden -PassThru
  [pscustomobject]@{ P = $p; Out = "$Work\pub\$id.out" }
}
function As($name, [string]$line) {
  $r = Start-As $name $line
  if (-not $r.P.WaitForExit(120000)) { $r.P.Kill($true); return [pscustomobject]@{ Code = -1; Text = 'não terminou em 120 s' } }
  [pscustomobject]@{ Code = $r.P.ExitCode; Text = (Get-Content -Raw -Encoding utf8 $r.Out -ErrorAction SilentlyContinue) }
}
function CliAs($name, [string]$a) { As $name "`"$Svc`" cli $a" }

# ── O que o Windows diz ──
function Acl($p) { (Get-Acl -LiteralPath $p) }
function Owner($p) { (Acl $p).GetOwner([Security.Principal.SecurityIdentifier]).Value }
function Sids($p) { @((Acl $p).GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier]) | Where-Object AccessControlType -eq 'Allow' | ForEach-Object { $_.IdentityReference.Value } | Sort-Object -Unique) }
function SvcPid { [int](Get-CimInstance Win32_Service -Filter "Name='KyriosChronos'").ProcessId }
function SvcState { "$((Get-Service KyriosChronos -ErrorAction SilentlyContinue).Status)" }
function Pipe-Ready { [IO.Directory]::GetFiles('\\.\pipe\') -contains '\\.\pipe\KyriosChronos' }
function Stop-Svc { & $Svc stop | Out-Null; Until { (SvcState) -eq 'Stopped' } 40 | Out-Null }
function Start-Svc { & $Svc start | Out-Null; Until { (SvcState) -eq 'Running' -and (Pipe-Ready) } 40 | Out-Null }
function Run-Setup { $p = Start-Process $Setup '/S' -PassThru; if (-not $p.WaitForExit(180000)) { $p.Kill(); throw 'instalador travou' }; $p.ExitCode }
function Task-File($name, $script, $cron, $extra = @{}) {
  $f = "$Work\pub\$name.json"
  (@{ name = $name; scriptPath = $script; cronExpression = $cron } + $extra) | ConvertTo-Json | Set-Content -Encoding utf8NoBOM $f
  $f
}
function Shot($name) {
  Add-Type -AssemblyName System.Windows.Forms, System.Drawing
  $b = [Windows.Forms.SystemInformation]::VirtualScreen
  $bmp = [Drawing.Bitmap]::new($b.Width, $b.Height)
  [Drawing.Graphics]::FromImage($bmp).CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size)
  $bmp.Save("$Shots\$name.png")
}
function Ui { $o = & node $Cdp @args 2>&1 | Out-String; [pscustomobject]@{ Ok = $LASTEXITCODE -eq 0; Text = $o.Trim() } }
function Window-Vars($port) { @{ WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--remote-debugging-port=$port --lang=en-US" } }
function Close-Windows { Get-Process KyriosChronos -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2 }

Remove-Item -Recurse -Force $Work -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force "$Work\pub", $Shots, "$Work\fora" | Out-Null
& icacls "$Work\pub" /grant '*S-1-5-32-545:(OI)(CI)M' | Out-Null
'segredo' | Set-Content "$Work\fora\alheio.txt"
New-Account kyrana   # entra só pelo serviço, com escopos
New-Account kyrbia   # liberada na pasta de dados
$fora = (Acl "$Work\fora").Sddl, (Acl "$Work\fora\alheio.txt").Sddl

Scenario 'Instalador: máquina limpa' {
  Check 'instala em silêncio' ((Run-Setup) -eq 0)
  Check 'janela e serviço em Program Files' ((Test-Path $Gui) -and (Test-Path $Svc))
  Check 'quem não usava serviço continua sem' ((SvcState) -eq '')
  $h = (Get-FileHash $Svc).Hash
  $null = As kyrana "copy /y %SystemRoot%\System32\whoami.exe `"$Svc`""
  Check 'conta comum não altera os executáveis' ((Get-FileHash $Svc).Hash -eq $h)
}

Scenario 'Permissões: pasta criada antes por uma conta comum' {
  $r = As kyrbia "mkdir `"$Data\sub`" && echo x> `"$Data\sub\meu.txt`" && mklink /J `"$Data\atalho`" `"$Work\fora`""
  Check 'a conta comum preparou a pasta' ($r.Code -eq 0) $r.Text
  & $Svc install; Check 'install' ($LASTEXITCODE -eq 0)
  Check 'serviço de pé, canal aberto' (Until { (SvcState) -eq 'Running' -and (Pipe-Ready) } 40)
  Check 'dono passa a ser Administradores' ((Owner $Data) -eq 'S-1-5-32-544') (Owner $Data)
  Check 'a pasta não herda de ProgramData' (Acl $Data).AreAccessRulesProtected
  $want = @('S-1-5-18', 'S-1-5-32-544', $Me) | Sort-Object
  Check 'só SYSTEM, Administradores e quem instalou' ("$(Sids $Data)" -eq "$want") "$(Sids $Data)"
  Check 'arquivo que já existia também foi trancado' (("$(Sids "$Data\sub\meu.txt")" -eq "$want") -and (Owner "$Data\sub\meu.txt") -eq 'S-1-5-32-544') "$(Owner "$Data\sub\meu.txt") $(Sids "$Data\sub\meu.txt")"
  Check 'junção plantada não levou a troca para fora' ("$fora" -eq "$((Acl "$Work\fora").Sddl, (Acl "$Work\fora\alheio.txt").Sddl)")
  Check 'quem criou a pasta perdeu o acesso' ((As kyrbia "type `"$Data\sub\meu.txt`"").Code -ne 0)
  foreach ($f in Get-ChildItem $Data -Recurse -File | Where-Object FullName -NotLike "$Data\atalho*") {
    Check "criado pelo serviço com a mesma permissão: $($f.Name)" ("$(Sids $f.FullName)" -eq "$want") "$(Sids $f.FullName)"
  }
  & cmd /c rmdir "$Data\atalho"
}

Scenario 'Serviço na sessão 0' {
  $p = Get-CimInstance Win32_Process -Filter "ProcessId=$(SvcPid)"
  Check 'sessão 0' ($p.SessionId -eq 0) $p.SessionId
  Check 'conta SYSTEM' ((Invoke-CimMethod -InputObject $p -MethodName GetOwnerSid).Sid -eq 'S-1-5-18')
  $s = (Kyr scheduler --json).Text | ConvertFrom-Json
  Check 'é ele quem agenda' ($s.alive -and $s.owner.role -eq 'service') $s
}

Scenario 'CLI pelo serviço, com outra conta' {
  $r = CliAs kyrana 'tasks list --json'
  Check 'não liberada: recusada' (($r.Code -eq 4) -and $r.Text -match 'cli\.notAllowed') "$($r.Code) $($r.Text)"
  Check 'nem lê o banco' ((As kyrana "copy /b `"$Data\kyrios.db`" nul").Code -ne 0)
  $r = Kyr access grant kyrana --scopes 'tasks,runs:view' --json
  Check 'administrador libera' ($r.Code -eq 0) $r.Text
  $bat = "$Work\pub\quem.bat"; "@whoami`r`n@echo sessao %SESSIONNAME%" | Set-Content -Encoding ascii $bat
  $r = CliAs kyrana "tasks create --from-file `"$(Task-File quem $bat '0 3 1 1 *')`" --json"
  Check 'cria tarefa' ($r.Code -eq 0) $r.Text
  $r = CliAs kyrana 'tasks list --json'
  Check 'lista' (($r.Code -eq 0) -and $r.Text -match 'quem') $r.Text
  $r = CliAs kyrana 'tasks run quem --follow'
  Check 'executa e acompanha' ($r.Code -eq 0) $r.Text
  Check 'roda como SYSTEM' ($r.Text -match 'nt [a-z]+\\s') $r.Text
  $r = CliAs kyrana 'backups list --json'
  Check 'fora do escopo: recusada' (($r.Code -eq 4) -and $r.Text -match 'cli\.forbidden') "$($r.Code) $($r.Text)"
  $r = CliAs kyrana 'access grant kyrana --scopes * --json'
  Check 'não se promove' (($r.Code -eq 4) -and $r.Text -match 'cli\.adminOnly') "$($r.Code) $($r.Text)"
  $a = (Kyr logs --kind audit --json --limit 200).Text
  Check 'auditoria com a conta que o Windows viu' ($a -match 'kyrana') ($a.Substring(0, [Math]::Min(600, $a.Length)))
}

Scenario 'Named pipe' {
  $ps = '%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe -NoProfile -Command'
  $new = "`$p = New-Object IO.Pipes.NamedPipeServerStream('KyriosChronos','InOut',-1,'Byte','Asynchronous')"
  $r = As kyrana "$ps `"try { $new; exit 0 } catch { exit 7 }`""
  Check 'conta comum não cria outra instância com o serviço de pé' ($r.Code -eq 7) "$($r.Code) $($r.Text)"
  $net = [IO.Pipes.NamedPipeClientStream]::new($env:COMPUTERNAME, 'KyriosChronos', 'InOut')
  $refused = try { $net.Connect(3000); $net.WriteByte(1); $false } catch { $true } finally { $net.Dispose() }
  Check 'cliente pela rede é recusado' $refused
  Stop-Svc
  $r = Start-As kyrana "$ps `"$new; `$w = `$p.WaitForConnectionAsync(); 'pronto'; if (`$w.Wait(40000)) { `$b = New-Object byte[] 64; try { 'bytes=' + `$p.Read(`$b,0,64) } catch { 'bytes=0' } }; Start-Sleep 5`""
  Check 'com o serviço parado, a conta comum ocupa o nome' (Until { (Get-Content -Raw $r.Out -ErrorAction SilentlyContinue) -match 'pronto' } 30)
  $c = Kyr tasks list --json
  Start-Sleep 7
  $got = Get-Content -Raw $r.Out -ErrorAction SilentlyContinue
  Write-Host "        cliente: $($c.Code) $($c.Text.Substring(0, [Math]::Min(200, $c.Text.Length)))"
  Check 'o cliente não fala com o pipe dela' ($got -match 'bytes=0') $got
  $r.P.Kill($true)
  Start-Svc
  Check 'o serviço volta a atender' ((Kyr tasks list --json).Code -eq 0)
}

Scenario 'Agendamento e limite de tempo' {
  $ok = "$Work\pub\ok.bat"; '@echo ok' | Set-Content -Encoding ascii $ok
  Check 'cria tarefa de minuto em minuto' ((Kyr tasks create --from-file (Task-File minuto $ok '* * * * *') --json).Code -eq 0)
  Check 'o serviço a executa sozinho' (Until { $h = (Kyr history --target minuto --json).Text; $h -match '"success"' } 150)
  $null = Kyr tasks disable minuto
  $dir = "$Work\pub\pasta (x86) e espaco"; New-Item -ItemType Directory -Force $dir | Out-Null
  "@echo off`r`nping -n 300 127.0.0.1 >nul" | Set-Content -Encoding ascii "$dir\lento.bat"
  Check 'cria tarefa em pasta com parênteses' ((Kyr tasks create --from-file (Task-File lento "$dir\lento.bat" '0 3 1 1 *' @{ timeoutSecs = 5 }) --json).Code -eq 0)
  $r = Kyr tasks run lento --wait --json
  Check 'o limite encerra a execução' ($r.Text -match 'timeout' -and $r.Code -eq 5) "$($r.Code) $($r.Text)"
  Start-Sleep 2
  Check 'e o programa que ela abriu' (-not (Get-Process ping -ErrorAction SilentlyContinue))
}

Scenario 'Serviço que cai volta sozinho' {
  $old = SvcPid
  Stop-Process -Id $old -Force
  Check 'o Windows o reinicia' (Until { $p = SvcPid; $p -ne 0 -and $p -ne $old -and (Pipe-Ready) } 60)
  Check 'e a CLI atende' (Until { (Kyr tasks list --json).Code -eq 0 } 20)
}

Scenario 'Conta liberada na pasta (grant-access)' {
  & $Svc grant-access (Sid kyrbia) | Out-Null
  Check 'grant-access' ($LASTEXITCODE -eq 0)
  $want = @('S-1-5-18', 'S-1-5-32-544', $Me, (Sid kyrbia)) | Sort-Object
  foreach ($f in @($Data) + (Get-ChildItem $Data -Recurse).FullName) {
    if (Test-Path $f) { Check "liberada em $(Split-Path -Leaf $f)" ("$(Sids $f)" -eq "$want") "$(Sids $f)" }
  }
  $r = CliAs kyrbia 'tasks list --json'
  Check 'pelo serviço, usa tudo' ((CliAs kyrbia 'backups list --json').Code -eq 0) $r.Text
  $r = CliAs kyrbia 'access list --json'
  Check 'menos decidir sobre as contas' (($r.Code -eq 4) -and $r.Text -match 'cli\.adminOnly') "$($r.Code) $($r.Text)"
  Stop-Svc
  $r = CliAs kyrbia 'tasks list --json'
  Check 'com o serviço parado, abre o banco' (($r.Code -eq 0) -and $r.Text -match 'quem') "$($r.Code) $($r.Text)"
  $r = CliAs kyrana 'tasks list --json'
  Check 'a que só tem escopos, não' ($r.Code -ne 0) "$($r.Code) $($r.Text)"
  # O caso do #13: o serviço cria o `-shm` antes de a conta comum chegar.
  Start-Svc
  $r = As kyrbia "copy /b `"$Data\kyrios.db-shm`" nul"
  Check 'serviço primeiro: a conta ainda alcança o banco' ($r.Code -eq 0) $r.Text
  foreach ($f in Get-ChildItem $Data -Filter 'kyrios.db*') { Check "  $($f.Name) nasce com a permissão" ("$(Sids $f.FullName)" -eq "$want") "$(Sids $f.FullName)" }
}

Scenario 'Janela no modo direto' {
  Write-Host "        $((As kyrbia 'echo %USERPROFILE% %LOCALAPPDATA%').Text)"
  $w = Start-As kyrbia "`"$Gui`"" (Window-Vars 9331)
  $r = Ui 9331 wait 'Dashboard' 60
  Check 'conta liberada: abre' $r.Ok "$($r.Text)`n$(Get-Content -Raw $w.Out -ErrorAction SilentlyContinue)"
  $r = Ui 9331 text; Write-Host $r.Text
  Shot 'direto-liberada'
  Close-Windows
  $w = Start-As kyrana "`"$Gui`"" (Window-Vars 9332)
  Start-Sleep 12
  Shot 'direto-nao-liberada'
  $t = (Get-Process KyriosChronos -ErrorAction SilentlyContinue | ForEach-Object MainWindowTitle) -join ' | '
  Write-Host "        janelas: $t"
  Check 'conta não liberada: avisa em vez de sumir' ([bool]$t) (Get-Content -Raw $w.Out -ErrorAction SilentlyContinue)
  Close-Windows
}

Scenario 'Janela pelo serviço (--via-service)' {
  $null = Kyr access revoke kyrana
  $w = Start-As kyrana "`"$Gui`" --via-service" (Window-Vars 9333)
  $r = Ui 9333 wait 'No access to the service' 60
  Check 'não liberada: diz por quê' $r.Ok "$($r.Text)`n$(Get-Content -Raw $w.Out -ErrorAction SilentlyContinue)"
  Shot 'servico-sem-acesso'
  $null = Kyr access grant kyrana --scopes 'tasks,runs:view'
  $r = Ui 9333 click 'Try again'
  Check 'liberada: entra sem reabrir' ((Ui 9333 wait 'Tasks' 20).Ok) $r.Text
  $nav = (Ui 9333 eval '[...document.querySelectorAll("nav button, aside button")].map((b) => b.innerText.trim())').Text
  Write-Host "        menu: $nav"
  Check 'só as telas do escopo' ($nav -match 'Tasks' -and $nav -notmatch 'Backups|Logs|History|Network') $nav
  $null = Ui 9333 click 'Tasks'
  Check 'lista as tarefas' ((Ui 9333 wait 'quem' 20).Ok)
  # O clique cai na primeira tarefa da lista; qualquer uma serve.
  $r = Ui 9333 click 'Run now'
  Check 'executa pela tela' $r.Ok $r.Text
  Start-Sleep 6; Shot 'servico-tarefas'
  $a = (Kyr logs --kind audit --json --limit 200).Text
  Check 'auditoria window.* com a conta' ($a -match 'window\.task\.run') ($a.Substring(0, [Math]::Min(600, $a.Length)))
  Stop-Svc
  $r = Ui 9333 wait 'The service is not answering' 30
  Check 'serviço parado: avisa' $r.Ok $r.Text
  Shot 'servico-parado'
  Start-Svc
  Check 'serviço de volta: o aviso some' (Until { (Ui 9333 text).Text -notmatch 'The service is not answering' } 30)
  Check 'a janela não virou agendadora' (((Kyr scheduler --json).Text | ConvertFrom-Json).owner.role -eq 'service')
  Check 'log dela fica no perfil da conta' (Test-Path "C:\Users\kyrana*\AppData\Local\KyriosChronos\logs")
  Close-Windows
}

Scenario 'Limpeza de RAM pelo serviço' {
  # Não como administrador: elevado, o WebView2 ignora a porta de depuração.
  $w = Start-As kyrbia "`"$Gui`" --via-service" (Window-Vars 9334)
  $r = Ui 9334 wait 'Network' 60
  Check 'liberada na pasta: vê tudo' $r.Ok "$($r.Text)`n$(Get-Content -Raw $w.Out -ErrorAction SilentlyContinue)"
  # A combinação de páginas vem desligada; ligada, a medida cobre as quatro ações.
  $req = 'window.__TAURI_INTERNALS__.invoke("service_request", { method: "{0}", path: "/api/memory/{1}", body: {2} })'
  $cfg = (Ui 9334 eval $req.Replace('{0}', 'GET').Replace('{1}', 'config').Replace('{2}', 'null')).Text | ConvertFrom-Json
  $cfg.combinePages = $true
  $r = Ui 9334 eval $req.Replace('{0}', 'PUT').Replace('{1}', 'config').Replace('{2}', ($cfg | ConvertTo-Json -Compress))
  Check 'salva a configuração' $r.Ok $r.Text
  $null = Ui 9334 click 'RAM'
  Check 'tela aberta' ((Ui 9334 wait 'Clean now' 20).Ok)
  $null = Ui 9334 click 'Clean now'
  $done = Until { $script:h = (Ui 9334 eval $req.Replace('{0}', 'GET').Replace('{1}', 'history?limit=1').Replace('{2}', 'null')).Text; $script:h -match '"status"' } 60
  Write-Host "        $script:h"
  Shot 'ram'
  Check 'o serviço limpa, sem privilégio faltando' ($done -and $script:h -match '"status":"success"' -and $script:h -match '"errors":\[\]') $script:h
  Close-Windows
}

Scenario 'Atualizar por cima, com o serviço instalado' {
  $old = SvcPid
  Check 'instalador' ((Run-Setup) -eq 0)
  Check 'o serviço foi recriado e está de pé' (Until { (SvcState) -eq 'Running' -and (SvcPid) -ne $old -and (Pipe-Ready) } 60) (SvcState)
  Check 'tarefas continuam' ((Kyr tasks list --json).Text -match 'quem')
  Check 'liberadas na pasta continuam' ((Sids $Data) -contains (Sid kyrbia)) "$(Sids $Data)"
  Check 'liberadas no serviço continuam' ((CliAs kyrana 'tasks list --json').Code -eq 0)
}

Scenario 'Desinstalar' {
  $p = Start-Process "$App\uninstall.exe" "/S _?=$App" -PassThru
  Check 'desinstala' ($p.WaitForExit(120000) -and $p.ExitCode -eq 0) $p.ExitCode
  Check 'serviço removido' (Until { (SvcState) -eq '' } 30) (SvcState)
  Check 'dados ficam' (Test-Path "$Data\kyrios.db")
  Remove-Item -Recurse -Force $App -ErrorAction SilentlyContinue
}

Scenario 'Substituir o app Electron' {
  Remove-Item -Recurse -Force $Data
  & reg delete 'HKLM\Software\KyriosChronos' /f 2>$null | Out-Null
  $old = "$env:LOCALAPPDATA\KyriosChronos"
  New-Item -ItemType Directory -Force "$old\resources", "$Data\config" | Out-Null
  'x' | Set-Content "$old\resources\app.asar"; 'x' | Set-Content "$old\KyriosChronos.exe"
  $k = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\KyriosChronos'
  New-Item -Force $k | Out-Null; Set-ItemProperty $k InstallLocation $old
  '[{"Id":"a1","Name":"Do Electron","CronExpression":"0 3 * * *","ScriptPath":"C:\\Scripts\\b.ps1","Enabled":true}]' | Set-Content -Encoding utf8NoBOM "$Data\config\tasks.json"
  # O serviço antigo era o nssm.exe; aqui basta um registro com o mesmo nome.
  & sc.exe create KyriosChronos binPath= 'C:\Windows\System32\cmd.exe' start= demand | Out-Null
  Check 'instalador' ((Run-Setup) -eq 0)
  Check 'pasta e registro do Electron saíram' (-not (Test-Path $old) -and -not (Test-Path $k))
  Check 'serviço novo no lugar do antigo' (Until { (SvcState) -eq 'Running' -and (Pipe-Ready) } 60) (SvcState)
  Check 'aponta para o executável novo' ((Get-CimInstance Win32_Service -Filter "Name='KyriosChronos'").PathName -match 'kyrios-chronos-service')
  Check 'tarefa importada' ((Kyr tasks list --json).Text -match 'Do Electron')
  Check 'JSON antigo intacto' (Test-Path "$Data\config\tasks.json")
}

Section 'Log do serviço (fim)'
Get-Content "$Data\logs\service.log" -Tail 40 -ErrorAction SilentlyContinue
Section 'Resultado'
Write-Host "$($script:n) verificações, $($script:fails.Count) falhas"
$script:fails | ForEach-Object { Write-Host "  - $_" -ForegroundColor Red }
exit [int]($script:fails.Count -gt 0)
