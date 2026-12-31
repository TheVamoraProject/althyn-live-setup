import QtQuick
import QtQuick.Controls
import Qt5Compat.GraphicalEffects
import QtQuick.Window
import QtQuick.Layouts
import com.vamora.welcome

Window {
    id: root
    visible: true
    visibility: Window.FullScreen
    title: "VamoraOS Setup"
    color: "transparent"

    // Fonts
    FontLoader { id: interRegular;  source: "assets/fonts/inter/Inter-Regular.ttf"  }
    FontLoader { id: interMedium;   source: "assets/fonts/inter/Inter-Medium.ttf"   }
    FontLoader { id: interSemiBold; source: "assets/fonts/inter/Inter-SemiBold.ttf" }
    FontLoader { id: interBold;     source: "assets/fonts/inter/Inter-Bold.ttf"     }

    // Rust
    WelcomeController { id: controller }
    Component.onCompleted: {
        root.osName      = controller.os_name()
        root.selectedLang = controller.locale_code()
        root.bootMode     = controller.boot_mode()
        if (root.bootMode === "oem") {
            // First boot after an OEM install: go straight to the setup pages.
            var info = {}
            try { info = JSON.parse(controller.oem_info_json()) } catch (e) {}
            installFlow.oemSession = info.session || "session.vamora.althyn"
            // No auto-skip: the hello screen stays until the user presses ">".
        } else if (controller.has_flag("--install")) {
            // `althyn-setup --install`: skip the welcome pages, open the installer.
            directInstallTimer.start()
        }
    }
    Timer {
        id: directInstallTimer
        interval: 700; repeat: false
        onTriggered: { root.hasStarted = true; root.selectedChoice = "install"; root.currentPage = 6 }
    }
    property string bootMode: "live"

    // State
    property int  langIndex:   0
    property bool hasStarted:  false
    property int  currentPage: 0
    readonly property bool onDetailPage:   currentPage === 4
    readonly property bool onChooserPage:  currentPage === 3
    readonly property bool onAllSetPage:   currentPage === 5
    readonly property bool onLangPage:     currentPage === 1
    readonly property bool onInstallPage:  currentPage === 6
    readonly property bool onInstallDone:  currentPage === 6 && installFlow.onDone
    readonly property bool pillSingleBack: onDetailPage

    property string osName:       ""   // Takes it from /etc/os-release on start
    property string selectedLang: ""   // language chosen
    property string selectedChoice: ""   // Try Or install

    readonly property bool fwdEnabled: {
        if (onLangPage)    return selectedLang !== ""
        if (onChooserPage) return selectedChoice !== ""
        if (onInstallPage) return !installFlow.fwdBlocked
        return true
    }
    readonly property bool backEnabled: hasStarted && currentPage > 1 && !(onInstallPage && installFlow.backBlocked)

    // Animation
    property int  helloCharCount: 0     // typewriter character counter
    property bool introAnimDone:  false // typewriter state
    property int  _prevPage:      0     // previous page
    property bool _pagesReady:    false // so the animation dosnt start before the page is displayed
    // Theme comes from VamoraSys, like the Settings app and the status bar:
    //   vamorasys settings get appearance.theme         -> "light" | "dark" (anything else = dark)
    //   vamorasys settings get appearance.accent_color  -> "#rrggbb" (default #7dd3fc)
    property string sysTheme: ""
    property string sysAccent: ""
    function refreshTheme() {
        var t = ("" + controller.get_setting("appearance.theme")).trim().toLowerCase()
        var a = ("" + controller.get_setting("appearance.accent_color")).trim()
        if (t !== sysTheme) sysTheme = t
        if (a !== sysAccent) sysAccent = a
    }
    Timer { interval: 2000; running: true; repeat: true; triggeredOnStart: true; onTriggered: root.refreshTheme() }

    readonly property bool dark: sysTheme !== "light"
    readonly property color accent: /^#[0-9a-fA-F]{6}$/.test(sysAccent) ? sysAccent : "#7dd3fc"
    readonly property color accentInk: (0.299 * accent.r + 0.587 * accent.g + 0.114 * accent.b) > 0.6 ? "#18181b" : "#fafafa"
    // Settings-app zinc palette
    readonly property color ink:   dark ? "#f4f4f5" : "#18181b"
    readonly property color soft:  dark ? "#a1a1aa" : "#71717a"
    readonly property color mute:  dark ? "#71717a" : "#a1a1aa"
    readonly property color glass: dark ? Qt.rgba(0, 0, 0, 0.80) : Qt.rgba(0.98, 0.98, 0.98, 0.58)
    readonly property color tile:  dark ? Qt.rgba(0.094, 0.094, 0.106, 0.60) : Qt.rgba(1, 1, 1, 0.58)
    readonly property color hair:  dark ? Qt.rgba(1, 1, 1, 0.12) : Qt.rgba(0.89, 0.89, 0.91, 0.9)
    readonly property color hover: dark ? Qt.rgba(1, 1, 1, 0.08) : Qt.rgba(0.09, 0.09, 0.11, 0.06)
    readonly property color pick:  Qt.rgba(accent.r, accent.g, accent.b, dark ? 0.28 : 0.38)
    property real cornerRadius: root.visibility === Window.FullScreen ? 0 : 20

    // the languages
    readonly property var greetings: [
        { hello: "Hello!",        ready: "Are you ready?"        },
        { hello: "¡Hola!",        ready: "¿Estás listo?"         },
        { hello: "Bonjour !",     ready: "Êtes-vous prêt ?"      },
        { hello: "你好！",         ready: "你准备好了吗？"         },
        { hello: "مرحباً!",       ready: "هل أنت مستعد؟"        },
        { hello: "こんにちは！",  ready: "準備はいいですか？"     },
        { hello: "Hallo!",        ready: "Bist du bereit?"       },
        { hello: "Ciao!",         ready: "Sei pronto?"           },
        { hello: "Olá!",          ready: "Você está pronto?"     },
        { hello: "Привет!",       ready: "Готов?"                },
        { hello: "Merhaba!",      ready: "Hazır mısın?"          },
        { hello: "नमस्ते!",       ready: "क्या आप तैयार हैं?"    },
        { hello: "Hej!",          ready: "Är du redo?"           },
        { hello: "Cześć!",          ready: "Czy jesteś gotowy?"           },
        { hello: "سلام!",         ready: "آماده‌ای؟"             },
        { hello: "Γεια σου!",     ready: "Είσαι έτοιμος;"        },
        { hello: "Hello!",        ready: "C'mon start the setup already"        },
    ]

    // Language list shown on page 2 — sorted alphabetically by English name.
    // Each entry: code = POSIX locale code, native = name in its own script,
    // english = English name (empty string for English itself).
    readonly property var languages: [
        { code: "ar_SA.UTF-8", native: "العربية",         english: "Arabic"               },
        { code: "zh_CN.UTF-8", native: "中文（简体）",     english: "Chinese (Simplified)"  },
        { code: "zh_TW.UTF-8", native: "中文（繁體）",     english: "Chinese (Traditional)" },
        { code: "cs_CZ.UTF-8", native: "Čeština",          english: "Czech"                },
        { code: "da_DK.UTF-8", native: "Dansk",             english: "Danish"               },
        { code: "nl_NL.UTF-8", native: "Nederlands",        english: "Dutch"                },
        { code: "en_US.UTF-8", native: "English",           english: ""                     },
        { code: "fi_FI.UTF-8", native: "Suomi",             english: "Finnish"              },
        { code: "fr_FR.UTF-8", native: "Français",          english: "French"               },
        { code: "de_DE.UTF-8", native: "Deutsch",           english: "German"               },
        { code: "el_GR.UTF-8", native: "Ελληνικά",          english: "Greek"                },
        { code: "he_IL.UTF-8", native: "עברית",             english: "Hebrew"               },
        { code: "hi_IN.UTF-8", native: "हिन्दी",             english: "Hindi"                },
        { code: "hu_HU.UTF-8", native: "Magyar",            english: "Hungarian"            },
        { code: "id_ID.UTF-8", native: "Bahasa Indonesia",  english: "Indonesian"           },
        { code: "it_IT.UTF-8", native: "Italiano",          english: "Italian"              },
        { code: "ja_JP.UTF-8", native: "日本語",             english: "Japanese"             },
        { code: "ko_KR.UTF-8", native: "한국어",             english: "Korean"               },
        { code: "nb_NO.UTF-8", native: "Norsk Bokmål",      english: "Norwegian"            },
        { code: "fa_IR.UTF-8", native: "فارسی",             english: "Persian"              },
        { code: "pl_PL.UTF-8", native: "Polski",            english: "Polish"               },
        { code: "pt_BR.UTF-8", native: "Português",         english: "Portuguese (Brazil)"  },
        { code: "pt_PT.UTF-8", native: "Português",         english: "Portuguese (Portugal)"},
        { code: "ro_RO.UTF-8", native: "Română",            english: "Romanian"             },
        { code: "ru_RU.UTF-8", native: "Русский",           english: "Russian"              },
        { code: "es_ES.UTF-8", native: "Español",           english: "Spanish"              },
        { code: "sv_SE.UTF-8", native: "Svenska",           english: "Swedish"              },
        { code: "tr_TR.UTF-8", native: "Türkçe",            english: "Turkish"              },
        { code: "uk_UA.UTF-8", native: "Українська",        english: "Ukrainian"            },
        { code: "vi_VN.UTF-8", native: "Tiếng Việt",        english: "Vietnamese"           },
    ]

    // ── UI translations — keyed by 2-letter POSIX lang code; "zh_CN" / "zh_TW"
    // for the Simplified / Traditional split.  Keys:
    //   setup        top-bar title
    //   welcome      all-caps subtitle on Welcome page
    //   tosPrefix    text before the ToS link
    //   tosLink      clickable ToS link text
    //   chooser      "Choose your path" heading
    //   install      Install card label
    //   tryBtn       Try card label
    //   allSetTitle  "You're all set!" heading
    //   allSetSub    subtitle after osName on the All-set page
    //   tosTitle     Terms of Service page heading
    //   langTitle    Language-selection page heading
    readonly property var _tr: ({
        "en":   { setup:"VamoraOS Setup",          welcome:"WELCOME TO YOUR NEW HOME",
                  tosPrefix:"by continuing you are accepting our ", tosLink:"Terms of Service",
                  chooser:"Choose your path",       install:"Install",      tryBtn:"Try",
                  allSetTitle:"You're all set!",    allSetSub:"is ready to try",
                  tosTitle:"Terms of Service",      langTitle:"Select Language" },
        "ar":   { setup:"إعداد VamoraOS",           welcome:"مرحباً بك في منزلك الجديد",
                  tosPrefix:"بالمتابعة، أنت توافق على ", tosLink:"شروط الخدمة",
                  chooser:"اختر مسارك",             install:"تثبيت",         tryBtn:"تجربة",
                  allSetTitle:"أنت جاهز تماماً!",  allSetSub:"جاهز للتجربة",
                  tosTitle:"شروط الخدمة",           langTitle:"اختر اللغة" },
        "zh_CN":{ setup:"VamoraOS 设置",            welcome:"欢迎来到您的新家",
                  tosPrefix:"继续即表示同意",        tosLink:"服务条款",
                  chooser:"选择您的方式",            install:"安装",          tryBtn:"试用",
                  allSetTitle:"一切就绪！",          allSetSub:"已准备好试用",
                  tosTitle:"服务条款",               langTitle:"选择语言" },
        "zh_TW":{ setup:"VamoraOS 設定",            welcome:"歡迎來到您的新家",
                  tosPrefix:"繼續即表示同意",        tosLink:"服務條款",
                  chooser:"選擇您的方式",            install:"安裝",          tryBtn:"試用",
                  allSetTitle:"一切就緒！",          allSetSub:"已準備好試用",
                  tosTitle:"服務條款",               langTitle:"選擇語言" },
        "cs":   { setup:"Nastavení VamoraOS",       welcome:"VÍTEJTE VE VAŠEM NOVÉM DOMOVĚ",
                  tosPrefix:"pokračováním přijímáte naše ", tosLink:"Podmínky služby",
                  chooser:"Vyberte svou cestu",     install:"Nainstalovat", tryBtn:"Vyzkoušet",
                  allSetTitle:"Vše připraveno!",    allSetSub:"je připraven k vyzkoušení",
                  tosTitle:"Podmínky služby",        langTitle:"Vyberte jazyk" },
        "da":   { setup:"VamoraOS Opsætning",       welcome:"VELKOMMEN TIL DIT NYE HJEM",
                  tosPrefix:"ved at fortsætte accepterer du vores ", tosLink:"Servicevilkår",
                  chooser:"Vælg din vej",           install:"Installer",     tryBtn:"Prøv",
                  allSetTitle:"Alt er klar!",       allSetSub:"er klar til at prøve",
                  tosTitle:"Servicevilkår",          langTitle:"Vælg sprog" },
        "nl":   { setup:"VamoraOS Installatie",     welcome:"WELKOM IN UW NIEUWE THUIS",
                  tosPrefix:"door verder te gaan accepteer je onze ", tosLink:"Servicevoorwaarden",
                  chooser:"Kies uw pad",            install:"Installeren",   tryBtn:"Proberen",
                  allSetTitle:"Alles klaar!",       allSetSub:"is klaar om te proberen",
                  tosTitle:"Servicevoorwaarden",     langTitle:"Taal selecteren" },
        "fi":   { setup:"VamoraOS Asennus",         welcome:"TERVETULOA UUTEEN KOTIISI",
                  tosPrefix:"jatkamalla hyväksyt ",  tosLink:"käyttöehdot",
                  chooser:"Valitse polkusi",         install:"Asenna",        tryBtn:"Kokeile",
                  allSetTitle:"Kaikki valmista!",   allSetSub:"on valmis kokeiltavaksi",
                  tosTitle:"Käyttöehdot",            langTitle:"Valitse kieli" },
        "fr":   { setup:"Configuration VamoraOS",   welcome:"BIENVENUE DANS VOTRE NOUVEAU FOYER",
                  tosPrefix:"en continuant, vous acceptez nos ", tosLink:"Conditions d'utilisation",
                  chooser:"Choisissez votre parcours", install:"Installer",  tryBtn:"Essayer",
                  allSetTitle:"C'est parti !",      allSetSub:"est prêt à être essayé",
                  tosTitle:"Conditions d'utilisation", langTitle:"Choisir la langue" },
        "de":   { setup:"VamoraOS Einrichtung",     welcome:"WILLKOMMEN IN IHREM NEUEN ZUHAUSE",
                  tosPrefix:"durch Fortfahren akzeptieren Sie unsere ", tosLink:"Nutzungsbedingungen",
                  chooser:"Wählen Sie Ihren Weg",   install:"Installieren",  tryBtn:"Ausprobieren",
                  allSetTitle:"Alles bereit!",      allSetSub:"ist bereit zum Ausprobieren",
                  tosTitle:"Nutzungsbedingungen",    langTitle:"Sprache wählen" },
        "el":   { setup:"Ρύθμιση VamoraOS",         welcome:"ΚΑΛΩΣ ΗΡΘΑΤΕ ΣΤΟ ΝΕΟ ΣΑΣ ΣΠΙΤΙ",
                  tosPrefix:"συνεχίζοντας, αποδέχεστε τους ", tosLink:"Όρους Υπηρεσίας",
                  chooser:"Επιλέξτε τον δρόμο σας", install:"Εγκατάσταση", tryBtn:"Δοκιμή",
                  allSetTitle:"Όλα έτοιμα!",        allSetSub:"είναι έτοιμο για δοκιμή",
                  tosTitle:"Όροι Υπηρεσίας",         langTitle:"Επιλογή γλώσσας" },
        "he":   { setup:"הגדרת VamoraOS",           welcome:"ברוכים הבאים לביתכם החדש",
                  tosPrefix:"על ידי המשך, אתה מסכים ל", tosLink:"תנאי השירות",
                  chooser:"בחר את הדרך שלך",        install:"התקן",          tryBtn:"נסה",
                  allSetTitle:"הכל מוכן!",          allSetSub:"מוכן לניסיון",
                  tosTitle:"תנאי השירות",            langTitle:"בחר שפה" },
        "hi":   { setup:"VamoraOS सेटअप",           welcome:"अपने नए घर में आपका स्वागत है",
                  tosPrefix:"जारी रखने से आप हमारी ", tosLink:"सेवा शर्तें स्वीकार करते हैं",
                  chooser:"अपना रास्ता चुनें",      install:"इंस्टॉल करें",  tryBtn:"आज़माएं",
                  allSetTitle:"सब तैयार है!",       allSetSub:"आज़माने के लिए तैयार है",
                  tosTitle:"सेवा की शर्तें",         langTitle:"भाषा चुनें" },
        "hu":   { setup:"VamoraOS Beállítás",       welcome:"ÜDVÖZÖLJÜK AZ ÚJ OTTHONÁBAN",
                  tosPrefix:"a folytatással elfogadja a ", tosLink:"Felhasználási feltételeket",
                  chooser:"Válasszon utat",          install:"Telepítés",     tryBtn:"Kipróbálás",
                  allSetTitle:"Minden készen áll!", allSetSub:"kipróbálásra kész",
                  tosTitle:"Felhasználási feltételek", langTitle:"Nyelv kiválasztása" },
        "id":   { setup:"Pengaturan VamoraOS",      welcome:"SELAMAT DATANG DI RUMAH BARU ANDA",
                  tosPrefix:"dengan melanjutkan, Anda menyetujui ", tosLink:"Ketentuan Layanan",
                  chooser:"Pilih jalur Anda",        install:"Instal",        tryBtn:"Coba",
                  allSetTitle:"Semuanya siap!",      allSetSub:"siap untuk dicoba",
                  tosTitle:"Ketentuan Layanan",       langTitle:"Pilih bahasa" },
        "it":   { setup:"Configurazione VamoraOS",  welcome:"BENVENUTO NELLA TUA NUOVA CASA",
                  tosPrefix:"continuando, accetti i nostri ", tosLink:"Termini di servizio",
                  chooser:"Scegli il tuo percorso", install:"Installare",    tryBtn:"Provare",
                  allSetTitle:"Tutto pronto!",       allSetSub:"è pronto per essere provato",
                  tosTitle:"Termini di servizio",    langTitle:"Seleziona la lingua" },
        "ja":   { setup:"VamoraOS セットアップ",     welcome:"新しいホームへようこそ",
                  tosPrefix:"続行することで ",         tosLink:"利用規約に同意",
                  chooser:"プランを選択",            install:"インストール",   tryBtn:"試す",
                  allSetTitle:"準備完了！",           allSetSub:"を試す準備ができました",
                  tosTitle:"利用規約",                langTitle:"言語を選択" },
        "ko":   { setup:"VamoraOS 설정",             welcome:"새로운 홈에 오신 것을 환영합니다",
                  tosPrefix:"계속하면 당사의 ",       tosLink:"서비스 약관에 동의",
                  chooser:"경로를 선택하세요",        install:"설치",          tryBtn:"체험",
                  allSetTitle:"모든 준비 완료!",     allSetSub:"체험 준비가 되었습니다",
                  tosTitle:"서비스 약관",             langTitle:"언어 선택" },
        "nb":   { setup:"VamoraOS Oppsett",         welcome:"VELKOMMEN TIL DITT NYE HJEM",
                  tosPrefix:"ved å fortsette godtar du våre ", tosLink:"Vilkår for bruk",
                  chooser:"Velg din vei",            install:"Installer",     tryBtn:"Prøv",
                  allSetTitle:"Alt klart!",          allSetSub:"er klar til å prøves",
                  tosTitle:"Vilkår for bruk",        langTitle:"Velg språk" },
        "fa":   { setup:"راه‌اندازی VamoraOS",      welcome:"به خانه جدیدتان خوش آمدید",
                  tosPrefix:"با ادامه دادن، ",       tosLink:"شرایط خدمات را می‌پذیرید",
                  chooser:"مسیر خود را انتخاب کنید", install:"نصب",          tryBtn:"امتحان",
                  allSetTitle:"همه چیز آماده است!", allSetSub:"آماده امتحان است",
                  tosTitle:"شرایط خدمات",            langTitle:"انتخاب زبان" },
        "pl":   { setup:"Konfiguracja VamoraOS",    welcome:"WITAJ W SWOIM NOWYM DOMU",
                  tosPrefix:"kontynuując, akceptujesz nasze ", tosLink:"Warunki korzystania",
                  chooser:"Wybierz swoją ścieżkę",  install:"Zainstaluj",    tryBtn:"Wypróbuj",
                  allSetTitle:"Wszystko gotowe!",    allSetSub:"jest gotowy do wypróbowania",
                  tosTitle:"Warunki korzystania",    langTitle:"Wybierz język" },
        "pt":   { setup:"Configuração VamoraOS",    welcome:"BEM-VINDO À SUA NOVA CASA",
                  tosPrefix:"ao continuar, você aceita nossos ", tosLink:"Termos de serviço",
                  chooser:"Escolha o seu caminho",  install:"Instalar",      tryBtn:"Experimentar",
                  allSetTitle:"Tudo pronto!",        allSetSub:"está pronto para experimentar",
                  tosTitle:"Termos de serviço",      langTitle:"Selecionar idioma" },
        "ro":   { setup:"Configurare VamoraOS",     welcome:"BUN VENIT ÎN NOUL TĂU ACASĂ",
                  tosPrefix:"continuând, ești de acord cu ", tosLink:"Termenii serviciului",
                  chooser:"Alege calea ta",          install:"Instalează",    tryBtn:"Încearcă",
                  allSetTitle:"Totul e gata!",       allSetSub:"este gata de încercat",
                  tosTitle:"Termenii serviciului",   langTitle:"Selectați limba" },
        "ru":   { setup:"Настройка VamoraOS",       welcome:"ДОБРО ПОЖАЛОВАТЬ В ВАШ НОВЫЙ ДОМ",
                  tosPrefix:"продолжая, вы принимаете наши ", tosLink:"Условия использования",
                  chooser:"Выберите путь",           install:"Установить",    tryBtn:"Попробовать",
                  allSetTitle:"Готово!",             allSetSub:"готов к пробному запуску",
                  tosTitle:"Условия использования",  langTitle:"Выбрать язык" },
        "es":   { setup:"Configuración VamoraOS",   welcome:"BIENVENIDO A TU NUEVO HOGAR",
                  tosPrefix:"al continuar, aceptas nuestros ", tosLink:"Términos de servicio",
                  chooser:"Elige tu camino",         install:"Instalar",      tryBtn:"Probar",
                  allSetTitle:"¡Todo listo!",        allSetSub:"está listo para probar",
                  tosTitle:"Términos de servicio",   langTitle:"Seleccionar idioma" },
        "sv":   { setup:"VamoraOS Inställning",     welcome:"VÄLKOMMEN TILL DITT NYA HEM",
                  tosPrefix:"genom att fortsätta godkänner du våra ", tosLink:"Användarvillkor",
                  chooser:"Välj din väg",            install:"Installera",    tryBtn:"Prova",
                  allSetTitle:"Allt klart!",         allSetSub:"är redo att prova",
                  tosTitle:"Användarvillkor",         langTitle:"Välj språk" },
        "tr":   { setup:"VamoraOS Kurulumu",        welcome:"YENİ EVİNİZE HOŞ GELDİNİZ",
                  tosPrefix:"devam ederek ",          tosLink:"Hizmet Şartlarımızı kabul edersiniz",
                  chooser:"Yolunuzu seçin",          install:"Yükle",         tryBtn:"Dene",
                  allSetTitle:"Her şey hazır!",      allSetSub:"denemeye hazır",
                  tosTitle:"Hizmet Şartları",         langTitle:"Dil seçin" },
        "uk":   { setup:"Налаштування VamoraOS",    welcome:"ЛАСКАВО ПРОСИМО ДО ВАШОГО НОВОГО ДОМУ",
                  tosPrefix:"продовжуючи, ви приймаєте наші ", tosLink:"Умови використання",
                  chooser:"Оберіть свій шлях",       install:"Встановити",    tryBtn:"Спробувати",
                  allSetTitle:"Все готово!",         allSetSub:"готовий до спроби",
                  tosTitle:"Умови використання",     langTitle:"Вибрати мову" },
        "vi":   { setup:"Thiết lập VamoraOS",       welcome:"CHÀO MỪNG ĐẾN NGÔI NHÀ MỚI CỦA BẠN",
                  tosPrefix:"bằng cách tiếp tục, bạn đồng ý với ", tosLink:"Điều khoản dịch vụ",
                  chooser:"Chọn con đường của bạn", install:"Cài đặt",       tryBtn:"Dùng thử",
                  allSetTitle:"Tất cả đã sẵn sàng!", allSetSub:"sẵn sàng để dùng thử",
                  tosTitle:"Điều khoản dịch vụ",    langTitle:"Chọn ngôn ngữ" },
    })

    // Returns the translation object for the active language.
    // Checks the 5-char prefix first (distinguishes zh_CN from zh_TW),
    // then the 2-char language code, then falls back to English.
    readonly property var i18n: {
        var c5 = root.selectedLang.substring(0, 5)      // e.g. "zh_CN"
        var c2 = root.selectedLang.split("_")[0]        // e.g. "zh"
        return _tr[c5] || _tr[c2] || _tr["en"]
    }

    // timer for switching
    Timer {
        id: langTimer
        interval: 3200
        running: !root.hasStarted
        repeat: true
        onTriggered: langFadeOut.start()
    }

    SequentialAnimation {
        id: langFadeOut
        NumberAnimation {
            target: greetGroup; property: "opacity"
            to: 0; duration: 280; easing.type: Easing.InQuad
        }
        ScriptAction {
            script: root.langIndex = (root.langIndex + 1) % root.greetings.length
        }
        NumberAnimation {
            target: greetGroup; property: "opacity"
            to: 1; duration: 280; easing.type: Easing.OutQuad
        }
    }

    // ── Typewriter: bouncy character-reveal for "Hello!" (intro only) ──────
    Timer {
        id: typewriterTimer
        interval: 85
        running: true
        repeat: true
        onTriggered: {
            if (root.helloCharCount < root.greetings[0].hello.length) {
                root.helloCharCount++
                charBounce.restart()
            } else {
                root.introAnimDone = true
                typewriterTimer.stop()
            }
        }
    }


    // ── Battery status ─────────────────────────────────────────────────────
    property int  batteryPercent:  controller.battery_percent()
    property bool batteryCharging: controller.battery_charging()

    Timer {
        interval: 15000; running: true; repeat: true
        onTriggered: {
            root.batteryPercent  = controller.battery_percent()
            root.batteryCharging = controller.battery_charging()
        }
    }

    // ══════════════════════════════════════════════════════════════════════
    // SCENE ROOT — everything gets clipped to cornerRadius as one unit
    // ══════════════════════════════════════════════════════════════════════
    Item {
        id: sceneRoot
        anchors.fill: parent
        layer.enabled: root.cornerRadius > 0
        layer.effect: OpacityMask {
            maskSource: cornerMask
        }

    // ══════════════════════════════════════════════════════════════════════
    // BACKGROUND  — light-blue base + blurred floating blobs
    // ══════════════════════════════════════════════════════════════════════

    // Base layer — background image
    Item {
        id: bgScene
        anchors.fill: parent

        Image {
            anchors.fill: parent
            source: "assets/backgrounds/lock-sky.jpg"
            fillMode: Image.PreserveAspectCrop
        }
    }

    // Blur layer — blurred background, no recursive capture
    FastBlur {
        anchors.fill: parent
        source: bgScene
        radius: 48
    }

    // ══════════════════════════════════════════════════════════════════════
    // FROSTED-GLASS CARD
    // ══════════════════════════════════════════════════════════════════════

    // The card — clip: true rounds the blur + content together
    Rectangle {
        id: frostedCard
        // The installer pages get (almost) the whole window, like the partition editor.
        readonly property bool big: root.currentPage === 6
        readonly property real bigMargin: 40
        width:  big ? Math.max(Math.min(root.width * 0.70, 810), root.width - 2 * bigMargin)
                    : Math.min(root.width * 0.70, 810)
        height: big ? Math.max(Math.min(root.height * 0.81, 550), root.height - 2 * bigMargin)
                    : Math.min(root.height * 0.81, 550)
        Behavior on width  { NumberAnimation { duration: 360; easing.type: Easing.OutCubic } }
        Behavior on height { NumberAnimation { duration: 360; easing.type: Easing.OutCubic } }
        anchors.centerIn: parent
        radius: 24
        clip: true
        color: "transparent"

        // Layer 2: frosted white overlay
        Rectangle {
            anchors.fill: parent
            radius: frostedCard.radius
            color: root.glass
        }

        // Layer 3: 1 px border (sits on top so radius matches)
        Rectangle {
            anchors.fill: parent
            color: "transparent"
            radius: frostedCard.radius
            border.color: root.hair
            border.width: 1
        }    // PAGE TRANSITIONS  — slide + fade in/out on every page change
    // ══════════════════════════════════════════════════════════════════════

    // Wait one event-loop tick after startup so the initial state doesn't
    // trigger a spurious transition.
    Timer {
        id: pagesReadyTimer
        interval: 0; running: true; repeat: false
        onTriggered: root._pagesReady = true
    }

    onCurrentPageChanged: {
        if (!root._pagesReady) return

        var dir      = currentPage > _prevPage ? 1 : -1
        var allPages = [helloPage, langPage, tosPage, chooserPage, tosDetailPage, allSetPage, installFlow]
        var leaving  = allPages[_prevPage]
        var entering = allPages[currentPage]
        _prevPage    = currentPage

        // When landing on the language page, scroll the list to the
        // pre-selected (system) language after the slide-in completes.
        if (currentPage === 1) scrollToLangTimer.restart()
        if (currentPage === 6) installFlow.begin()

        // Slide + fade the leaving page out
        leavingOpacity.target = leaving
        leavingOpacity.start()
        leavingSlide.target = leaving
        leavingSlide.to = -28 * dir
        leavingSlide.start()

        // Prime the entering page just off-screen, then bring it in
        entering.pageSlide = 28 * dir
        entering.opacity   = 0
        enterDelay.pendingPage = entering
        enterDelay.restart()
    }

    // ── Leaving page ───────────────────────────────────────────────────────
    NumberAnimation {
        id: leavingOpacity
        property: "opacity"; to: 0
        duration: 200; easing.type: Easing.InQuad
    }
    NumberAnimation {
        id: leavingSlide
        property: "pageSlide"
        duration: 220; easing.type: Easing.InQuad
    }

    // ── Entering page (starts slightly after leaving begins) ──────────────
    NumberAnimation {
        id: enteringOpacity
        property: "opacity"; to: 1
        duration: 310; easing.type: Easing.OutQuad
    }
    NumberAnimation {
        id: enteringSlide
        property: "pageSlide"; to: 0
        duration: 390; easing.type: Easing.OutBack
        easing.overshoot: 0.7
    }

    Timer {
        id: enterDelay
        interval: 55; repeat: false
        property var pendingPage: null
        onTriggered: {
            if (pendingPage === null) return
            enteringOpacity.target = pendingPage
            enteringOpacity.start()
            enteringSlide.target = pendingPage
            enteringSlide.start()
        }
    }

    // Scrolls the language list to the currently selected language.
    // Delayed so it fires after the page slide-in animation finishes.
    Timer {
        id: scrollToLangTimer
        interval: 460   // slide-in takes ~390 ms + 55 ms delay = ~445 ms
        repeat: false
        onTriggered: {
            if (root.selectedLang === "") return
            for (var i = 0; i < root.languages.length; i++) {
                if (root.languages[i].code === root.selectedLang) {
                    langList.positionViewAtIndex(i, ListView.Center)
                    return
                }
            }
        }
    }

    // ══════════════════════════════════════════════════════════════════════
    // KEYBOARD SHORTCUTS
    // ══════════════════════════════════════════════════════════════════════

    // Left/Right pick a card (Install is on the left, Try is on the right);
    // Enter/Return commits whichever one is currently selected — same as
    // tapping the forward arrow.
    Shortcut {
        sequence: "Left"
        enabled: root.onChooserPage
        onActivated: root.selectedChoice = "install"
    }
    Shortcut {
        sequence: "Right"
        enabled: root.onChooserPage
        onActivated: root.selectedChoice = "try"
    }
    Shortcut {
        sequence: "Return"
        enabled: root.onChooserPage && root.selectedChoice !== ""
        onActivated: {
            if (root.selectedChoice === "install") {
                root.currentPage = 6
            } else if (root.selectedChoice === "try") {
                controller.finish_setup()
            }
        }
    }

    Shortcut {
        sequence: "Ctrl+Shift+Q"
        context: Qt.ApplicationShortcut
        onActivated: controller.request_exit()
    }

}
