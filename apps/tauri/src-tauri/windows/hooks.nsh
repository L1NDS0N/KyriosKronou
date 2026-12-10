; Hooks do instalador NSIS do Tauri (bundle.windows.nsis.installerHooks).
;
; Esta versão SUBSTITUI o app Electron. O que precisa acontecer, e por quê:
;
; - O instalador novo é por máquina (Program Files, HKLM). O Electron instalava
;   por usuário em %LOCALAPPDATA% e registrava em HKCU; por isso a tela padrão de
;   "versão anterior" do Tauri não o enxerga, e é aqui que ele é removido. Isso
;   é proposital: a tela padrão rodaria o desinstalador do Electron, que
;   pergunta se apaga os dados — um "Não" ali levaria embora o que o app novo
;   precisa importar.
; - Os dados em %ProgramData%\KyriosChronos NUNCA são tocados. O app novo
;   importa tasks.json/history.json na primeira abertura (kyrios-core/legacy.rs)
;   e deixa os JSON intactos.
; - O serviço "KyriosChronos" é parado antes de copiar arquivos (o executável
;   dele fica travado enquanto roda) e reinstalado no fim se já existia, agora
;   apontando para o kyrios-chronos-service.exe. Quem não usava serviço continua
;   sem serviço.
; - Decisões por código de saída, nunca pelo texto: a saída do `sc`/`net` vem
;   traduzida no idioma do Windows.

!include LogicLib.nsh
!include WordFunc.nsh
!include WinMessages.nsh

!define KC_SERVICE "KyriosChronos"
!define KC_LEGACY_UNINST "Software\Microsoft\Windows\CurrentVersion\Uninstall\KyriosChronos"
!define KC_LEGACY_KEY "Software\KyriosChronos"
; Carrega "havia serviço" do PREINSTALL para o POSTINSTALL (e através do
; desinstalador da versão anterior, que roda no meio e remove o serviço).
!define KC_FLAG_KEY "Software\KyriosChronos\Installer"
!define KC_FLAG_VALUE "RestoreService"

!macro KC_STOP_SERVICE_IF_PRESENT
  nsExec::ExecToLog 'sc.exe query "${KC_SERVICE}"'
  Pop $0
  ${If} $0 == 0
    WriteRegDWORD HKLM "${KC_FLAG_KEY}" "${KC_FLAG_VALUE}" 1
    DetailPrint "Parando o serviço ${KC_SERVICE}..."
    nsExec::ExecToLog 'net.exe stop "${KC_SERVICE}"'
    Pop $0
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREINSTALL
  !insertmacro KC_STOP_SERVICE_IF_PRESENT

  ; ── App Electron anterior ──
  ReadRegStr $1 HKCU "${KC_LEGACY_UNINST}" "InstallLocation"
  ${If} $1 != ""
    DetailPrint "Removendo a versão Electron em $1 (dados preservados)..."
    nsExec::ExecToLog 'taskkill.exe /F /IM KyriosChronos.exe'
    Pop $0
    Sleep 1000

    ; Só apaga a pasta se ela for mesmo o Electron: InstallLocation vem do
    ; registro, e um valor errado não pode virar RMDir /r em pasta alheia.
    ${If} ${FileExists} "$1\resources\app.asar"
    ${AndIf} ${FileExists} "$1\KyriosChronos.exe"
      RMDir /r "$1"
    ${Else}
      DetailPrint "Pasta não parece ser o Kyrios Chronos Electron; mantida."
    ${EndIf}

    ; Atalhos eram por usuário.
    SetShellVarContext current
    Delete "$SMPROGRAMS\Kyrios Chronos\Kyrios Chronos.lnk"
    Delete "$SMPROGRAMS\Kyrios Chronos\Uninstall Kyrios Chronos.lnk"
    RMDir "$SMPROGRAMS\Kyrios Chronos"
    Delete "$DESKTOP\Kyrios Chronos.lnk"
    SetShellVarContext all

    ; O Electron pôs a pasta no PATH do usuário.
    ReadRegStr $2 HKCU "Environment" "Path"
    ${WordReplace} $2 "$1;" "" "+" $3
    ${WordReplace} $3 ";$1" "" "+" $3
    ${If} $3 != $2
      WriteRegExpandStr HKCU "Environment" "Path" $3
      SendMessage ${HWND_BROADCAST} ${WM_SETTINGCHANGE} 0 "STR:Environment" /TIMEOUT=5000
    ${EndIf}

    DeleteRegKey HKCU "${KC_LEGACY_UNINST}"
    DeleteRegValue HKCU "${KC_LEGACY_KEY}" "InstallDir"
    DeleteRegKey /ifempty HKCU "${KC_LEGACY_KEY}"
  ${EndIf}
!macroend

!macro NSIS_HOOK_POSTINSTALL
  ReadRegDWORD $0 HKLM "${KC_FLAG_KEY}" "${KC_FLAG_VALUE}"
  ${If} $0 == 1
    DetailPrint "Registrando o serviço ${KC_SERVICE}..."
    ; `install` substitui o registro existente (o do NSSM, do Electron).
    nsExec::ExecToLog '"$INSTDIR\kyrios-chronos-service.exe" install'
    Pop $0
    ${If} $0 == 0
      DeleteRegValue HKLM "${KC_FLAG_KEY}" "${KC_FLAG_VALUE}"
      DeleteRegKey /ifempty HKLM "${KC_FLAG_KEY}"
    ${Else}
      ; A marca fica: a próxima instalação tenta de novo.
      MessageBox MB_ICONEXCLAMATION|MB_OK "O serviço ${KC_SERVICE} não pôde ser registrado (código $0). Instale-o depois em Configurações > Serviço do Windows.$\r$\nThe ${KC_SERVICE} service could not be registered (code $0). Install it later from Settings > Windows Service." /SD IDOK
    ${EndIf}
  ${EndIf}
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  ; Também roda quando um instalador mais novo remove este antes de copiar o
  ; seu: a marca grava que havia serviço, e o POSTINSTALL dele o recria.
  !insertmacro KC_STOP_SERVICE_IF_PRESENT
  nsExec::ExecToLog '"$INSTDIR\kyrios-chronos-service.exe" uninstall'
  Pop $0
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
!macroend
