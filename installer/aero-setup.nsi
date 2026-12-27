; =============================================================================
; AERO — Advanced Engineering Runtime Environment
; Official Windows x64 NSIS Installer Script (Unicode / MUI2 / User-Scope)
; Motto: Less Code. More Possibilities.
; =============================================================================

Unicode True

!define PRODUCT_NAME "AERO Native Compiler"
!define PRODUCT_SHORT "AERO"
!define PRODUCT_VERSION "0.5.0"
!define VSIX_VERSION "0.5.1"
!define PRODUCT_PUBLISHER "AERO Language Project"
!define PRODUCT_UNINST_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCT_SHORT}"

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"
!include "Sections.nsh"

; --- General Settings ---
Name "${PRODUCT_NAME} ${PRODUCT_VERSION}"
OutFile "dist\AERO-${PRODUCT_VERSION}-Setup-x64.exe"
InstallDir "$LOCALAPPDATA\AERO"
InstallDirRegKey HKCU "Software\${PRODUCT_SHORT}" "InstallDir"
RequestExecutionLevel user
ShowInstDetails show
ShowUnInstDetails show
SetCompressor /SOLID lzma
ManifestDPIAware true

; --- Version Info (PE Properties) ---
VIProductVersion "${PRODUCT_VERSION}.0"
VIAddVersionKey "ProductName" "${PRODUCT_NAME}"
VIAddVersionKey "CompanyName" "${PRODUCT_PUBLISHER}"
VIAddVersionKey "FileDescription" "AERO Native Programming Language Installer (x64)"
VIAddVersionKey "FileVersion" "${PRODUCT_VERSION}.0"
VIAddVersionKey "ProductVersion" "${PRODUCT_VERSION}"
VIAddVersionKey "LegalCopyright" "MIT License - AERO Project"

; --- Optional Official User-Supplied AERO Logo (Never Fabricated) ---
!if /FileExists "..\assets\branding\logo.ico"
  !define MUI_ICON "..\assets\branding\logo.ico"
  !define MUI_UNICON "..\assets\branding\logo.ico"
  !define HAS_OFFICIAL_ICON
!endif

; --- Modern UI 2 Configuration ---
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_SMALLDESC

!define MUI_WELCOMEPAGE_TITLE "AERO ${PRODUCT_VERSION} Kurulum Sihirbazına Hoş Geldiniz"
!define MUI_WELCOMEPAGE_TEXT "Bu sihirbaz bilgisayarınıza AERO Native Compiler (LLVM x64), ARC derleme sistemi, standart kütüphane çalışma zamanı ve isteğe bağlı AERO Studio VS Code eklentisini kuracaktır.$\r$\n$\r$\nLess Code. More Possibilities.$\r$\n$\r$\nDevam etmek için İleri'ye tıklayın."

!define MUI_FINISHPAGE_TITLE "AERO ${PRODUCT_VERSION} Kurulumu Tamamlandı"
!define MUI_FINISHPAGE_TEXT "AERO bilgisayarınıza başarıyla kuruldu.$\r$\n$\r$\nYeni bir terminal (CMD veya PowerShell) açıp 'aero version' komutu ile kurulumu doğrulayabilirsiniz."
!define MUI_FINISHPAGE_SHOWREADME "$INSTDIR\YENILIKLER.md"
!define MUI_FINISHPAGE_SHOWREADME_TEXT "YENILIKLER.md sürüm notlarını aç"
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED

; --- Installer Pages ---
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

; --- Uninstaller Pages ---
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

; --- Languages ---
!insertmacro MUI_LANGUAGE "Turkish"
!insertmacro MUI_LANGUAGE "English"

; --- 64-bit Architecture Verification ---
Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "AERO Native Compiler yalnızca 64-bit (x86_64) Windows sistemlerde desteklenir."
    Abort
  ${EndIf}
  InitPluginsDir
FunctionEnd

Function un.onInit
  InitPluginsDir
FunctionEnd

; =============================================================================
; SECTION 1: CORE COMPILER & NATIVE RUNTIME (REQUIRED)
; =============================================================================
Section "AERO Native Compiler & Runtime (Zorunlu)" SecCore
  SectionIn RO

  SetOutPath "$INSTDIR"
  DetailPrint "AERO derleyici ve native runtime dosyaları kopyalanıyor..."

  File "..\target\release\aero.exe"
  File "..\target\release\aero_runtime.lib"
  File "..\README.md"
  File "..\YENILIKLER.md"
  File "..\LICENSE"

  !ifdef HAS_OFFICIAL_ICON
    File "..\assets\branding\logo.ico"
  !endif

  SetOutPath "$INSTDIR\docs"
  File "..\docs\*.md"

  SetOutPath "$INSTDIR"
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Registry metadata (HKCU - User Scope)
  WriteRegStr HKCU "Software\${PRODUCT_SHORT}" "InstallDir" "$INSTDIR"
  WriteRegStr HKCU "Software\${PRODUCT_SHORT}" "Version" "${PRODUCT_VERSION}"

  WriteRegStr HKCU "${PRODUCT_UNINST_KEY}" "DisplayName" "${PRODUCT_NAME} ${PRODUCT_VERSION}"
  WriteRegStr HKCU "${PRODUCT_UNINST_KEY}" "DisplayVersion" "${PRODUCT_VERSION}"
  WriteRegStr HKCU "${PRODUCT_UNINST_KEY}" "Publisher" "${PRODUCT_PUBLISHER}"
  WriteRegStr HKCU "${PRODUCT_UNINST_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${PRODUCT_UNINST_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegStr HKCU "${PRODUCT_UNINST_KEY}" "QuietUninstallString" '"$INSTDIR\Uninstall.exe" /S'
  WriteRegDWORD HKCU "${PRODUCT_UNINST_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${PRODUCT_UNINST_KEY}" "NoRepair" 1

  !ifdef HAS_OFFICIAL_ICON
    WriteRegStr HKCU "${PRODUCT_UNINST_KEY}" "DisplayIcon" "$INSTDIR\logo.ico"
  !else
    WriteRegStr HKCU "${PRODUCT_UNINST_KEY}" "DisplayIcon" "$INSTDIR\aero.exe"
  !endif

  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${PRODUCT_UNINST_KEY}" "EstimatedSize" "$0"
SectionEnd

; =============================================================================
; SECTION 2: ADD AERO TO USER PATH (SAFE / NO 1024-CHAR TRUNCATION)
; =============================================================================
Section "AERO CLI'yi Kullanıcı PATH'ine Ekle" SecPath
  DetailPrint "Kullanıcı PATH değişkeni güvenli biçimde güncelleniyor..."
  File "/oname=$PLUGINSDIR\update-path.ps1" "update-path.ps1"
  nsExec::ExecToLog 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$PLUGINSDIR\update-path.ps1" -Action add -Dir "$INSTDIR"'
  Pop $0
  ${If} $0 != 0
    DetailPrint "Uyarı: PATH güncelleme çıkış kodu: $0"
  ${Else}
    DetailPrint "PATH güncellendi: $INSTDIR"
  ${EndIf}
SectionEnd

; =============================================================================
; SECTION 3: AERO STUDIO — VS CODE EXTENSION (OPTIONAL, NON-BLOCKING)
; =============================================================================
Section "AERO Studio (VS Code Eklentisi)" SecVSCode
  DetailPrint "AERO Studio VS Code eklentisi kopyalanıyor..."

  SetOutPath "$INSTDIR\aero-studio"
  File "..\aero-studio\package.json"
  File "..\aero-studio\README.md"
  File "..\aero-studio\language-configuration.json"
  File "..\aero-studio\arc-language-configuration.json"
  File "..\aero-studio\aero-studio-${VSIX_VERSION}.vsix"
  File "..\aero-studio\install-aero-studio.bat"
  File "..\aero-studio\uninstall-aero-studio.bat"

  SetOutPath "$INSTDIR\aero-studio\src"
  File "..\aero-studio\src\extension.js"
  File "..\aero-studio\src\aero_predictor.js"

  SetOutPath "$INSTDIR\aero-studio\syntaxes"
  File "..\aero-studio\syntaxes\aero.tmLanguage.json"
  File "..\aero-studio\syntaxes\arc.tmLanguage.json"

  SetOutPath "$INSTDIR\aero-studio\snippets"
  File "..\aero-studio\snippets\aero.json"
  File "..\aero-studio\snippets\arc.json"

  SetOutPath "$INSTDIR"

  DetailPrint "VS Code algılanıyor ve AERO Studio kuruluyor (VS Code yoksa atlanır)..."
  nsExec::ExecToLog '"$SYSDIR\cmd.exe" /c ""$INSTDIR\aero-studio\install-aero-studio.bat" --silent"'
  Pop $0
  DetailPrint "AERO Studio kurulum adımı tamamlandı (çıkış kodu: $0)."
  DetailPrint "Daha sonra $INSTDIR\aero-studio\install-aero-studio.bat dosyasını tekrar çalıştırabilirsiniz."
SectionEnd

; =============================================================================
; SECTION 4: FILE ASSOCIATIONS (.ar & .arc) — OPTIONAL
; =============================================================================
Section ".ar ve .arc Dosya Uzantılarını İlişkilendir" SecAssoc
  DetailPrint ".ar ve .arc uzantıları HKCU üzerinde kaydediliyor..."

  WriteRegStr HKCU "Software\Classes\.ar" "" "AERO.SourceFile"
  WriteRegStr HKCU "Software\Classes\AERO.SourceFile" "" "AERO Source File"
  WriteRegStr HKCU "Software\Classes\.arc" "" "AERO.BuildConfig"
  WriteRegStr HKCU "Software\Classes\AERO.BuildConfig" "" "AERO Build Configuration"

  !ifdef HAS_OFFICIAL_ICON
    WriteRegStr HKCU "Software\Classes\AERO.SourceFile\DefaultIcon" "" "$INSTDIR\logo.ico,0"
    WriteRegStr HKCU "Software\Classes\AERO.BuildConfig\DefaultIcon" "" "$INSTDIR\logo.ico,0"
  !endif

  ${If} ${FileExists} "$LOCALAPPDATA\Programs\Microsoft VS Code\Code.exe"
    WriteRegStr HKCU "Software\Classes\AERO.SourceFile\shell\open\command" "" '"$LOCALAPPDATA\Programs\Microsoft VS Code\Code.exe" "%1"'
    WriteRegStr HKCU "Software\Classes\AERO.BuildConfig\shell\open\command" "" '"$LOCALAPPDATA\Programs\Microsoft VS Code\Code.exe" "%1"'
  ${EndIf}

  ; Notify Windows Shell of file association update
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'
SectionEnd

; =============================================================================
; SECTION 5: START MENU SHORTCUTS — OPTIONAL
; =============================================================================
Section "Başlat Menüsü Kısayolları" SecStartMenu
  CreateDirectory "$SMPROGRAMS\${PRODUCT_SHORT}"
  CreateShortCut "$SMPROGRAMS\${PRODUCT_SHORT}\AERO Studio Kurulumu (VS Code).lnk" "$INSTDIR\aero-studio\install-aero-studio.bat"
  CreateShortCut "$SMPROGRAMS\${PRODUCT_SHORT}\AERO Yenilikler.lnk" "$INSTDIR\YENILIKLER.md"
  CreateShortCut "$SMPROGRAMS\${PRODUCT_SHORT}\AERO Kaldır.lnk" "$INSTDIR\Uninstall.exe"
SectionEnd

; --- Component Descriptions ---
LangString DESC_SecCore ${LANG_TURKISH} "AERO native derleyici (aero.exe), LLVM x64 çalışma zamanı (aero_runtime.lib) ve resmi dokümantasyon."
LangString DESC_SecPath ${LANG_TURKISH} "Herhangi bir terminalden doğrudan 'aero' komutunu çalıştırabilmek için kurulum klasörünü kullanıcı PATH'ine ekler."
LangString DESC_SecVSCode ${LANG_TURKISH} "AERO Studio VS Code eklentisini (.vsix + kurulum .bat) kurar. VS Code kurulu değilse kurulumu engellemez."
LangString DESC_SecAssoc ${LANG_TURKISH} ".ar ve .arc dosyalarını Windows gezgininde AERO dosyası olarak tanımlar ve VS Code ile ilişkilendirir."
LangString DESC_SecStartMenu ${LANG_TURKISH} "Başlat Menüsüne AERO kısayollarını ekler."

LangString DESC_SecCore ${LANG_ENGLISH} "AERO native compiler (aero.exe), LLVM x64 runtime library (aero_runtime.lib), and official documentation."
LangString DESC_SecPath ${LANG_ENGLISH} "Adds AERO install folder to your User PATH so you can run 'aero' from any terminal."
LangString DESC_SecVSCode ${LANG_ENGLISH} "Installs the AERO Studio VS Code extension (.vsix + install .bat). Never blocks installation if VS Code is absent."
LangString DESC_SecAssoc ${LANG_ENGLISH} "Registers .ar and .arc file extensions in HKCU and associates them with VS Code when available."
LangString DESC_SecStartMenu ${LANG_ENGLISH} "Creates Start Menu shortcuts for AERO."

!insertmacro MUI_FUNCTION_DESCRIPTION_BEGIN
  !insertmacro MUI_DESCRIPTION_TEXT ${SecCore} $(DESC_SecCore)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecPath} $(DESC_SecPath)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecVSCode} $(DESC_SecVSCode)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecAssoc} $(DESC_SecAssoc)
  !insertmacro MUI_DESCRIPTION_TEXT ${SecStartMenu} $(DESC_SecStartMenu)
!insertmacro MUI_FUNCTION_DESCRIPTION_END

; =============================================================================
; UNINSTALLER SECTION
; =============================================================================
Section "Uninstall"
  DetailPrint "AERO PATH kaydı temizleniyor..."
  File "/oname=$PLUGINSDIR\update-path.ps1" "update-path.ps1"
  nsExec::ExecToLog 'powershell.exe -NoProfile -ExecutionPolicy Bypass -File "$PLUGINSDIR\update-path.ps1" -Action remove -Dir "$INSTDIR"'
  Pop $0

  ${If} ${FileExists} "$INSTDIR\aero-studio\uninstall-aero-studio.bat"
    DetailPrint "AERO Studio VS Code eklentisi kaldırılıyor..."
    nsExec::ExecToLog '"$SYSDIR\cmd.exe" /c ""$INSTDIR\aero-studio\uninstall-aero-studio.bat" --silent"'
    Pop $0
  ${EndIf}

  DetailPrint "Dosya ilişkilendirmeleri ve kayıt defteri temizleniyor..."
  DeleteRegKey HKCU "Software\Classes\.ar"
  DeleteRegKey HKCU "Software\Classes\.arc"
  DeleteRegKey HKCU "Software\Classes\AERO.SourceFile"
  DeleteRegKey HKCU "Software\Classes\AERO.BuildConfig"
  DeleteRegKey HKCU "Software\${PRODUCT_SHORT}"
  DeleteRegKey HKCU "${PRODUCT_UNINST_KEY}"
  System::Call 'shell32.dll::SHChangeNotify(i 0x08000000, i 0, i 0, i 0)'

  DetailPrint "Kısayollar ve kurulum dosyaları siliniyor..."
  RMDir /r "$SMPROGRAMS\${PRODUCT_SHORT}"
  RMDir /r "$INSTDIR\aero-studio"
  RMDir /r "$INSTDIR\docs"
  Delete "$INSTDIR\aero.exe"
  Delete "$INSTDIR\aero_runtime.lib"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\YENILIKLER.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\logo.ico"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"
SectionEnd
