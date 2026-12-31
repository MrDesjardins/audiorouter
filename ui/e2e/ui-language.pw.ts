import { expect, test } from "./browser-test";
import { openSettings } from "./workbench";

// Add each new shipped language to these maps and row lists.
const helpSearchByTag: Record<string, string> = {
  fr: "Appuyez sur Ctrl+K où que vous soyez",
  pl: "Naciśnij Ctrl+K w dowolnym miejscu",
  ru: "Нажмите Ctrl+K в любом месте",
  tr: "Herhangi bir yerde Ctrl+K ile",
  "zh-Hans": "在任意位置按 Ctrl+K",
};
const backByTag: Record<string, string> = {
  fr: "Retour à la route",
  pl: "Powrót do trasy",
  ru: "Назад к маршруту",
  tr: "Yola geri dön",
  "zh-Hans": "返回路由",
};
const gainEditorByTag: Record<string, string> = {
  fr: "Éditeur de gain",
  pl: "Edytor wzmocnienia",
  ru: "Редактор усиления",
  tr: "Kazanç düzenleyicisi",
  "zh-Hans": "增益编辑器",
};
const gainChoicesByTag: Record<string, string> = {
  fr: "Réglages rapides du gain",
  pl: "Wartości wzmocnienia",
  ru: "Значения усиления",
  tr: "Kazanç seçenekleri",
  "zh-Hans": "增益选项",
};

for (const [tag, pagesLabel, help, apiIntro, hotkeys, hotkeysIntro] of [
  [
    "fr",
    "Pages de paramètres",
    "Aide",
    "Envoyez des requêtes REST depuis ce PC",
    "Raccourcis clavier",
    "Ces raccourcis fonctionnent dans tout Windows",
  ],
  [
    "pl",
    "Strony ustawień",
    "Pomoc",
    "Używaj wywołań REST z tego komputera",
    "Skróty klawiszowe",
    "Skróty klawiszowe działające w całym systemie Windows",
  ],
  [
    "ru",
    "Страницы параметров",
    "Помощь",
    "Используйте вызовы REST с этого компьютера",
    "Сочетания клавиш",
    "Глобальные горячие клавиши Windows",
  ],
  [
    "tr",
    "Ayarlar sayfaları",
    "Yardım",
    "Bu bilgisayardan veya ev ağınızdaki bir aygıttan",
    "Klavye kısayolları",
    "AudioRouter sistem tepsisine küçültüldüğünde bile",
  ],
  ["zh-Hans", "设置页面", "帮助", "可从此电脑或家庭网络中的设备", "键盘快捷键", "即使 AudioRouter 已最小化到系统托盘"],
]) {
  test(`${tag}: Settings translates help, API, and keyboard shortcut copy`, async ({ page }) => {
    await page.goto("/route-harness.html");
    await openSettings(page, "Appearance");
    await page.getByRole("combobox", { name: "Language", exact: true }).selectOption(tag);
    const pages = page.getByRole("tablist", { name: pagesLabel });
    await pages.getByRole("tab", { name: help, exact: true }).click();
    await expect(page.getByText(helpSearchByTag[tag], { exact: false })).toBeVisible();
    await pages.getByRole("tab", { name: "API", exact: true }).click();
    await expect(page.getByText(apiIntro, { exact: false })).toBeVisible();
    await pages.getByRole("tab", { name: hotkeys, exact: true }).click();
    await expect(page.getByText(hotkeysIntro, { exact: false })).toBeVisible();
  });
}

for (const [tag, back, session, chooser, history, file, recording, recorder, library, search] of [
  [
    "fr",
    "Retour à la route",
    "Session",
    "Choisir une session",
    "Historique des modifications",
    "Fichier de session",
    "Enregistrement",
    "Enregistreur",
    "Bibliothèque d’enregistrements",
    "Rechercher des enregistrements",
  ],
  [
    "pl",
    "Powrót do trasy",
    "Sesja",
    "Wybierz sesję",
    "Historia zmian",
    "Plik sesji",
    "Nagrywanie",
    "Nagrywarka",
    "Biblioteka nagrań",
    "Szukaj nagrań",
  ],
  [
    "ru",
    "Назад к маршруту",
    "Сессия",
    "Выберите сессию",
    "История изменений",
    "Файл сессии",
    "Запись",
    "Рекордер",
    "Библиотека записей",
    "Поиск записей",
  ],
  [
    "tr",
    "Yola geri dön",
    "Oturum",
    "Oturum seç",
    "Değişiklik geçmişi",
    "Oturum dosyası",
    "Kayıt",
    "Kaydedici",
    "Kayıt kitaplığı",
    "Kayıtlarda ara",
  ],
  ["zh-Hans", "返回路由", "会话", "选择会话", "更改历史", "会话文件", "录音", "录音器", "录音库", "搜索录音"],
]) {
  test(`${tag}: Session and Recording use the selected language`, async ({ page }) => {
    await page.goto("/route-harness.html");
    await openSettings(page, "Appearance");
    await page.getByRole("combobox", { name: "Language", exact: true }).selectOption(tag);
    await page.getByRole("button", { name: back, exact: true }).click();
    await page.getByRole("tab", { name: session, exact: true }).click();
    await expect(page.getByRole("combobox", { name: chooser, exact: true })).toBeVisible();
    await expect(page.getByRole("heading", { name: file, exact: true })).toBeVisible();
    await expect(page.getByRole("heading", { name: history, exact: true })).toBeVisible();
    await page.getByRole("tab", { name: recording, exact: true }).click();
    await expect(page.getByRole("heading", { name: recorder, exact: true })).toBeVisible();
    await expect(page.getByRole("region", { name: library }).getByRole("searchbox", { name: search })).toBeVisible();
  });
}

test("switches between French and Simplified Chinese and restores the selected language", async ({ page }) => {
  await page.goto("/route-harness.html");
  await openSettings(page, "Appearance");
  await page.getByRole("combobox", { name: "Language", exact: true }).selectOption({ label: "Français" });
  await expect(page.locator("html")).toHaveAttribute("lang", "fr");
  await expect(page.getByRole("tab", { name: "Apparence", exact: true })).toBeVisible();
  const frenchSearch = page.getByRole("searchbox", { name: "Rechercher un paramètre" });
  await frenchSearch.fill("lang");
  await expect(page.getByRole("tablist", { name: "Pages de paramètres" }).getByRole("tab")).toHaveText(["Apparence"]);
  await frenchSearch.press("Escape");

  await page.getByRole("combobox", { name: "Langue", exact: true }).selectOption({ label: "简体中文" });
  await expect(page.locator("html")).toHaveAttribute("lang", "zh-Hans");
  await expect(page.getByRole("tab", { name: "外观", exact: true })).toBeVisible();
  await page.getByRole("searchbox", { name: "查找设置" }).fill("语言");
  await expect(page.getByRole("tablist", { name: "设置页面" }).getByRole("tab")).toHaveText(["外观"]);

  await page.reload();
  await page.getByRole("button", { name: "设置", exact: true }).click();
  await page.getByRole("tab", { name: "外观", exact: true }).click();
  await expect(page.getByRole("combobox", { name: "语言", exact: true })).toHaveValue("zh-Hans");
});

for (const [tag, back, heading, undo, redo, legend] of [
  [
    "fr",
    "Retour à la route",
    "Flux du signal",
    "Annuler la disposition",
    "Rétablir la disposition",
    "Légende du canevas",
  ],
  ["pl", "Powrót do trasy", "Przepływ sygnału", "Cofnij układ", "Ponów układ", "Legenda płótna"],
  ["ru", "Назад к маршруту", "Поток сигнала", "Отменить расположение", "Повторить расположение", "Легенда холста"],
  ["tr", "Yola geri dön", "Sinyal akışı", "Yerleşimi geri al", "Yerleşimi yinele", "Tuval açıklaması"],
  ["zh-Hans", "返回路由", "信号流", "撤销布局", "重做布局", "画布图例"],
]) {
  test(`${tag}: localizes the canvas heading, layout actions, and legend`, async ({ page }) => {
    await page.goto("/route-harness.html");
    await openSettings(page, "Appearance");
    await page.getByRole("combobox", { name: "Language", exact: true }).selectOption(tag);
    await page.getByRole("button", { name: back, exact: true }).click();
    await expect(page.getByText(heading, { exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: undo, exact: true })).toBeVisible();
    await expect(page.getByRole("button", { name: redo, exact: true })).toBeVisible();
    await expect(page.getByText(legend, { exact: true })).toBeVisible();
  });
}

for (const [tag, back, tools, card, title, group, browse, hint, closeDialog] of [
  [
    "fr",
    "Retour à la route",
    "Outils",
    "Source d’application",
    "Ajouter une source de capture d’application",
    "Groupe d’applications",
    "Parcourir pour trouver un .exe",
    "Saisissez le chemin complet du fichier .exe de l’application.",
    "Fermer le sélecteur d’application",
  ],
  [
    "pl",
    "Powrót do trasy",
    "Narzędzia",
    "Aplikacja jako źródło",
    "Dodaj źródło przechwytywania aplikacji",
    "Grupa aplikacji",
    "Przeglądaj pliki .exe",
    "Wpisz pełną ścieżkę do pliku .exe aplikacji.",
    "Zamknij wybór aplikacji",
  ],
  [
    "ru",
    "Назад к маршруту",
    "Инструменты",
    "Источник приложения",
    "Добавить источник захвата приложения",
    "Группа приложений",
    "Обзор .exe",
    "Введите полный путь к файлу .exe приложения.",
    "Закрыть выбор приложения",
  ],
  [
    "tr",
    "Yola geri dön",
    "Araçlar",
    "Uygulama kaynağı",
    "Bir uygulama yakalama kaynağı ekle",
    "Uygulama grubu",
    ".exe gözat",
    "Uygulamanın .exe dosyasının tam yolunu yazın.",
    "Uygulama seçiciyi kapat",
  ],
  [
    "zh-Hans",
    "返回路由",
    "工具",
    "应用音频源",
    "添加应用捕获来源",
    "应用组",
    "浏览 .exe",
    "请输入应用 .exe 文件的完整路径。",
    "关闭应用选择器",
  ],
]) {
  test(`${tag}: the application picker uses the language catalog`, async ({ page }) => {
    await page.goto("/route-harness.html");
    await openSettings(page, "Appearance");
    await page.getByRole("combobox", { name: "Language", exact: true }).selectOption(tag);
    await page.getByRole("button", { name: back, exact: true }).click();
    await page.getByRole("tab", { name: tools, exact: true }).click();
    await page.locator(".tool-card").filter({ hasText: card }).click();
    const dialog = page.getByRole("dialog", { name: title, exact: true });
    await expect(dialog).toBeVisible();
    await dialog.getByRole("button", { name: group, exact: true }).click();
    await dialog.getByRole("button", { name: browse, exact: true }).click();
    await expect(dialog.locator(".application-picker-status")).toContainText(hint);
    await dialog.getByRole("button", { name: closeDialog, exact: true }).click();
    await expect(dialog).toBeHidden();
  });
}

for (const [tag, tools, search, common, guide, gain, help, properties, enabled] of [
  [
    "fr",
    "Outils",
    "Rechercher un outil",
    "Outils courants",
    "Créer une route audio",
    "Gain",
    "Augmentez ou réduisez le niveau du son en décibels.",
    "Propriétés",
    "Activé",
  ],
  [
    "pl",
    "Narzędzia",
    "Znajdź narzędzie",
    "Popularne narzędzia",
    "Jak zbudować trasę",
    "Wzmocnienie",
    "Zwiększ lub zmniejsz głośność dźwięku, w decybelach.",
    "Właściwości",
    "Włączone",
  ],
  [
    "ru",
    "Инструменты",
    "Найти инструмент",
    "Популярные инструменты",
    "Как собрать маршрут",
    "Усиление",
    "Делает звук громче или тише в децибелах.",
    "Свойства",
    "Включено",
  ],
  [
    "tr",
    "Araçlar",
    "Araç bul",
    "Yaygın araçlar",
    "Yol nasıl kurulur",
    "Kazanç",
    "Sesi desibel cinsinden daha yüksek veya daha kısık yapın.",
    "Özellikler",
    "Etkin",
  ],
  [
    "zh-Hans",
    "工具",
    "查找工具",
    "常用工具",
    "如何建立音频路由",
    "增益",
    "以分贝为单位提高或降低声音的电平。",
    "属性",
    "启用",
  ],
]) {
  test(`${tag}: the tool shelf, search, and selected tool use the language catalog`, async ({ page }) => {
    await page.goto("/route-harness.html");
    await openSettings(page, "Appearance");
    await page.getByRole("combobox", { name: "Language", exact: true }).selectOption(tag);
    await page.getByRole("button", { name: backByTag[tag] }).click();
    await page.getByRole("tab", { name: tools, exact: true }).click();
    await expect(page.getByRole("heading", { name: common })).toBeVisible();
    await expect(page.getByText(guide, { exact: true })).toBeVisible();
    await page.getByRole("searchbox", { name: search }).fill(gain);
    const tool = page.getByRole("button", { name: gain, exact: true });
    await tool.hover();
    await expect(page.locator(".tool-shelf-description")).toContainText(help);
    await tool.click();
    await page.getByRole("tab", { name: properties, exact: true }).click();
    await expect(page.locator(".tool-description")).toHaveText(help);
    await expect(page.getByRole("checkbox", { name: enabled, exact: true })).toBeVisible();
    const editor = page.getByRole("region", { name: gainEditorByTag[tag], exact: true });
    await expect(editor.getByRole("group", { name: gainChoicesByTag[tag], exact: true })).toBeVisible();
  });
}

// The header status and the Setup check summary are one-line slots of a fixed width.
for (const tag of ["pl", "ru", "tr"]) {
  test(`${tag}: the muted status and a short setup summary are not cut off`, async ({ page }) => {
    await page.addInitScript((tag) => {
      localStorage.setItem("audiorouter.ui.language", tag);
      const finding = (severity: string) => ({
        code: "cableRate",
        severity,
        sessionId: "test",
        sessionName: "Test",
        message: "message",
        fix: "fix",
      });
      Object.assign(window, {
        // The harness starts with the microphone privacy mute on.
        __routeFixtureRunning: true,
        __routeFixtureSetupCheck: {
          findings: [finding("problem"), finding("tip")],
          truncated: 0,
          sessionsChecked: 2,
          devicesChecked: 8,
          notChecked: [],
        },
      });
    }, tag);
    await page.goto("/route-harness.html");
    const cutOff = (selector: string) => page.locator(selector).evaluate((el) => el.scrollWidth - el.clientWidth);
    await expect(page.locator(".audio-run-state.is-mic-muted")).toBeVisible();
    expect(await cutOff(".audio-run-state")).toBeLessThanOrEqual(0);
    await page
      .getByRole("tab")
      .filter({ has: page.getByTestId("status-problem-indicator") })
      .click();
    await expect(page.locator(".setup-check-summary")).toContainText("2");
    expect(await cutOff(".setup-check-summary")).toBeLessThanOrEqual(0);
  });
}
