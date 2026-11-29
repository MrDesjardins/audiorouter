/* Visible text of the guide scripts, by page language (<html lang>: en, fr, zh-Hans).
   English is the key, so English pages need no table and a string with no
   translation shows in English. t("Text {n}", { n: 3 }) fills {n}.
   Keep every t("...") / tr("...") literal in guides.js, guide-animation.js,
   guide-playback.js and guide-signal.js present in BOTH tables:
   site/guide-i18n.test.mjs checks it. Control names follow the app's own
   French and Simplified Chinese (ui/src/i18n/locales). */
(() => {
  "use strict";
  const html = (document.documentElement.lang || "en").toLowerCase();
  const lang = html.startsWith("zh") ? "zh-Hans" : html.startsWith("fr") ? "fr" : "en";
  const nb = String.fromCharCode(0xa0); // no-break space
  // French: no-break space before : ; ! ? and around « ».
  const french = (s) => s.replace(/(\S) ([:;!?»])/g, "$1" + nb + "$2").replace(/« /g, "«" + nb);
  const tables = {
    fr: {
      "Copy link to {title}": "Copier le lien vers « {title} »",
      "Section link copied.": "Lien de la section copié.",
      "Link copied": "Lien copié",
      "Copy the section link from the address bar.": "Copiez le lien de la section depuis la barre d’adresse.",
      "{n} visual guide": "{n} guide visuel",
      "{n} visual guides": "{n} guides visuels",
      "Audio signal example": "Exemple de signal audio",
      "An illustrative input and output comparison. The diagram is not a measurement or an audio preview.":
        "Une comparaison illustrative entre l’entrée et la sortie. Ce schéma n’est ni une mesure ni un aperçu audio.",
      "Input → output": "Entrée → sortie",
      "Input and output shown over the same interval.": "Entrée et sortie affichées sur la même durée.",
      "IN": "ENT.",
      "OUT": "SORT.",
      "RMS — · PK —": "RMS — · PIC —",
      "CLIPS 0": "ÉCRÊTAGE 0",
      "Example: {db} dB changes amplitude; timing stays the same.":
        "Exemple : {db} dB modifient l’amplitude ; le déroulement dans le temps reste identique.",
      "Volume at {percent}% changes this source's level; 100% is unity.":
        "Un volume à {percent} % modifie le niveau de cette source ; 100 % correspond au gain unitaire.",
      "Loud passages above the threshold are turned down by the ratio; quiet passages keep their level. Compare the IN and OUT heights from 4 s.":
        "Les passages forts au-dessus du seuil sont atténués selon le ratio ; les passages faibles gardent leur niveau. Comparez les hauteurs ENT. et SORT. à partir de 4 s.",
      "The output never crosses the ceiling, even in the loud passage from 4 s; quieter parts pass unchanged.":
        "La sortie ne dépasse jamais le plafond, même dans le passage fort à partir de 4 s ; les parties plus faibles passent sans changement.",
      "Between phrases the quiet background stays below the threshold and is turned down; the voice passes through.":
        "Entre les phrases, le fond sonore faible reste sous le seuil et il est atténué ; la voix passe.",
      "The target lowers while the separate control signal is active, then recovers.":
        "La cible baisse tant que le signal de commande séparé est actif, puis elle remonte.",
      "Ducking active": "Atténuation active",
      "The same sound arrives later. Across these eight seconds a short delay is a small shift to the right; listen for the later start.":
        "Le même son arrive plus tard. Sur ces huit secondes, un court retard se traduit par un léger décalage vers la droite ; écoutez le début retardé.",
      "More waveform cycles in the same interval means higher pitch. The example is schematic.":
        "Plus il y a de cycles d’onde sur la même durée, plus la hauteur est élevée. L’exemple est schématique.",
      "Noise or unwanted transients are reduced. Stronger cleanup can also affect wanted detail.":
        "Le bruit et les transitoires indésirables sont réduits. Un nettoyage plus fort peut aussi altérer des détails utiles.",
      "Ceiling {db} dB": "Plafond {db} dB",
      "Illustration • not an audio measurement": "Illustration • pas une mesure audio",
      "Traces drawn from the example audio · the line marks what you hear now":
        "Tracés dessinés à partir de l’audio de l’exemple · la ligne marque ce que vous entendez",
      "{title} animation controls": "Commandes de l’animation : {title}",
      "Signal example": "Exemple de signal",
      "Play example": "Lire l’exemple",
      "Play animation": "Lancer l’animation",
      "Record example": "Enregistrer l’exemple",
      "Stop recording": "Arrêter l’enregistrement",
      "Play recording": "Lire l’enregistrement",
      "Seek example": "Position dans l’exemple",
      "Stop example": "Arrêter l’exemple",
      "Stop animation": "Arrêter l’animation",
      "Pause recording": "Mettre l’enregistrement en pause",
      "Playing once": "Lecture unique",
      "Playing · repeats": "Lecture · en boucle",
      "Paused": "En pause",
      "Stopped": "Arrêté",
      "Audio could not resume": "Impossible de reprendre le son",
      "Finished": "Terminé",
      "Starting audio example…": "Démarrage de l’exemple sonore…",
      "Audio could not start": "Impossible de démarrer le son",
      "Preparing synthetic recording…": "Préparation de l’enregistrement synthétique…",
      "Recording synthetic audio through Recorder": "Enregistrement d’un son synthétique avec l’enregistreur",
      "Recording example could not start": "Impossible de lancer l’enregistrement de l’exemple",
      "Take ready · play it from Audio File": "Prise prête · lisez-la depuis Fichier audio",
      "Paused · completed take remains ready": "En pause · la prise terminée reste prête",
      "Opening the completed take…": "Ouverture de la prise terminée…",
      "Playing the completed take from Audio File": "Lecture de la prise terminée depuis Fichier audio",
      "The completed example could not play": "Impossible de lire l’exemple terminé",
      "Recording complete · play it from Audio File": "Enregistrement terminé · lisez-le depuis Fichier audio",
      "Reduced motion": "Animations réduites",
      "Static diagram": "Schéma fixe",
      "Ready · 8 seconds": "Prêt · 8 secondes",
      "Ready · 8 second loop": "Prêt · boucle de 8 secondes",
      "Example inputs and output": "Entrées et sortie de l’exemple",
      "Follow the sound": "Suivre le son",
      "Listen to": "Écouter",
      "Listen to example signal": "Choisir le signal de l’exemple à écouter",
      "Waveforms and levels come from the example samples, before the browser monitor gain is set to 50%. Use the Play/Record controls above for every listening choice.":
        "Les formes d’onde et les niveaux viennent des échantillons de l’exemple, avant que le gain d’écoute du navigateur soit réglé à 50 %. Pour chaque écoute, utilisez les commandes Lire et Enregistrer ci-dessus.",
      "Processed output": "Sortie traitée",
      " · control only": " · signal de commande uniquement",
      "{label}, eight-second sample waveform": "{label}, forme d’onde de l’échantillon de huit secondes",
      "RMS — · Peak —": "RMS — · Pic —",
      "RMS {rms} · Peak {peak} dBFS": "RMS {rms} · Pic {peak} dBFS",
      "RMS {rms} · PK {pk}": "RMS {rms} · PIC {pk}",
      "CLIPS {n}": "ÉCRÊTAGE {n}",
      "Input A · drums & bass": "Entrée A · batterie et basse",
      "Input B · bell melody": "Entrée B · mélodie de cloches",
      "Music input · drums & bass": "Entrée musique · batterie et basse",
      "Trigger reference · voice-like phrases": "Référence du déclencheur · phrases proches d’une voix",
      "Input · synthetic sung voice, slightly out of tune": "Entrée · voix chantée synthétique, légèrement fausse",
      "Generated sine source": "Source sinusoïdale générée",
      "Example file · beat & melody": "Fichier d’exemple · rythme et mélodie",
      "PC A · source signal": "PC A · signal source",
      "Input · {source}": "Entrée · {source}",
      "voice-like phrase with background": "phrase proche d’une voix avec bruit de fond",
      "lesson source": "source de la leçon",
      "Duck output · music only": "Sortie d’atténuation automatique · musique seule",
      "PC B · received output": "PC B · sortie reçue",
      "Tool output": "Sortie de l’outil",
    },
    "zh-Hans": {
      "Copy link to {title}": "复制“{title}”的链接",
      "Section link copied.": "已复制本节链接。",
      "Link copied": "链接已复制",
      "Copy the section link from the address bar.": "请从地址栏复制本节链接。",
      "{n} visual guide": "{n} 份可视化指南",
      "{n} visual guides": "{n} 份可视化指南",
      "Audio signal example": "音频信号示例",
      "An illustrative input and output comparison. The diagram is not a measurement or an audio preview.":
        "输入与输出的示意对比。此图不是测量结果，也不是音频预览。",
      "Input → output": "输入 → 输出",
      "Input and output shown over the same interval.": "输入和输出显示在同一时间段内。",
      "IN": "输入",
      "OUT": "输出",
      "RMS — · PK —": "RMS — · 峰值 —",
      "CLIPS 0": "削波 0",
      "Example: {db} dB changes amplitude; timing stays the same.": "示例：{db} dB 会改变幅度，时间不变。",
      "Volume at {percent}% changes this source's level; 100% is unity.":
        "音量 {percent}% 会改变该音源的电平；100% 为原始电平。",
      "Loud passages above the threshold are turned down by the ratio; quiet passages keep their level. Compare the IN and OUT heights from 4 s.":
        "高于阈值的响亮部分会按比率被压低，较轻的部分保持原有电平。请对比 4 秒起“输入”和“输出”的高度。",
      "The output never crosses the ceiling, even in the loud passage from 4 s; quieter parts pass unchanged.":
        "输出不会超过上限，即使在 4 秒起的响亮片段也是如此；较轻的部分原样通过。",
      "Between phrases the quiet background stays below the threshold and is turned down; the voice passes through.":
        "在语句之间，安静的背景低于阈值，被压低；人声则正常通过。",
      "The target lowers while the separate control signal is active, then recovers.":
        "在单独的控制信号活动期间，目标音量会降低，之后恢复。",
      "Ducking active": "正在压低",
      "The same sound arrives later. Across these eight seconds a short delay is a small shift to the right; listen for the later start.":
        "同一声音稍后才出现。在这八秒里，较短的延迟表现为向右的小幅平移；请听延后的起点。",
      "More waveform cycles in the same interval means higher pitch. The example is schematic.":
        "同样的时间内波形周期越多，音高越高。此示例为示意。",
      "Noise or unwanted transients are reduced. Stronger cleanup can also affect wanted detail.":
        "噪声或多余的瞬态被削减。降噪过强也会影响需要保留的细节。",
      "Ceiling {db} dB": "上限 {db} dB",
      "Illustration • not an audio measurement": "示意图 • 并非音频测量",
      "Traces drawn from the example audio · the line marks what you hear now":
        "曲线由示例音频绘制 · 竖线标出你当前听到的位置",
      "{title} animation controls": "{title} 动画控件",
      "Signal example": "信号示例",
      "Play example": "播放示例",
      "Play animation": "播放动画",
      "Record example": "录制示例",
      "Stop recording": "停止录制",
      "Play recording": "播放录音",
      "Seek example": "示例进度",
      "Stop example": "停止示例",
      "Stop animation": "停止动画",
      "Pause recording": "暂停录音",
      "Playing once": "播放一次",
      "Playing · repeats": "播放中 · 循环",
      "Paused": "已暂停",
      "Stopped": "已停止",
      "Audio could not resume": "无法恢复音频",
      "Finished": "已结束",
      "Starting audio example…": "正在启动音频示例…",
      "Audio could not start": "无法启动音频",
      "Preparing synthetic recording…": "正在准备合成录音…",
      "Recording synthetic audio through Recorder": "正在通过录音器录制合成音频",
      "Recording example could not start": "无法开始录制示例",
      "Take ready · play it from Audio File": "录音已就绪 · 请从音频文件环节播放",
      "Paused · completed take remains ready": "已暂停 · 完成的录音仍可播放",
      "Opening the completed take…": "正在打开完成的录音…",
      "Playing the completed take from Audio File": "正在从音频文件环节播放完成的录音",
      "The completed example could not play": "无法播放完成的示例",
      "Recording complete · play it from Audio File": "录制完成 · 请从音频文件环节播放",
      "Reduced motion": "已减少动态效果",
      "Static diagram": "静态示意图",
      "Ready · 8 seconds": "就绪 · 8 秒",
      "Ready · 8 second loop": "就绪 · 8 秒循环",
      "Example inputs and output": "示例的输入与输出",
      "Follow the sound": "跟随声音",
      "Listen to": "试听",
      "Listen to example signal": "选择要试听的示例信号",
      "Waveforms and levels come from the example samples, before the browser monitor gain is set to 50%. Use the Play/Record controls above for every listening choice.":
        "波形和电平来自示例采样，此时浏览器的监听增益尚未降到 50%。每种试听都请使用上方的“播放/录制”控件。",
      "Processed output": "处理后的输出",
      " · control only": " · 仅作控制",
      "{label}, eight-second sample waveform": "{label}，八秒示例波形",
      "RMS — · Peak —": "RMS — · 峰值 —",
      "RMS {rms} · Peak {peak} dBFS": "RMS {rms} · 峰值 {peak} dBFS",
      "RMS {rms} · PK {pk}": "RMS {rms} · 峰值 {pk}",
      "CLIPS {n}": "削波 {n}",
      "Input A · drums & bass": "输入 A · 鼓与贝斯",
      "Input B · bell melody": "输入 B · 钟声旋律",
      "Music input · drums & bass": "音乐输入 · 鼓与贝斯",
      "Trigger reference · voice-like phrases": "触发参考 · 类似人声的语句",
      "Input · synthetic sung voice, slightly out of tune": "输入 · 合成歌声，略有走音",
      "Generated sine source": "生成的正弦信号源",
      "Example file · beat & melody": "示例文件 · 节拍与旋律",
      "PC A · source signal": "电脑 A · 源信号",
      "Input · {source}": "输入 · {source}",
      "voice-like phrase with background": "带背景声的类人声语句",
      "lesson source": "示例音源",
      "Duck output · music only": "自动压低输出 · 仅音乐",
      "PC B · received output": "电脑 B · 接收到的输出",
      "Tool output": "工具输出",
    },
  };
  const table = tables[lang] || {};
  function t(text, vars) {
    let out = Object.hasOwn(table, text) ? table[text] : text;
    if (lang === "fr") out = french(out);
    return vars ? out.replace(/\{(\w+)\}/g, (_, key) => String(vars[key] ?? "")) : out;
  }
  window.AudioRouterGuideI18n = Object.freeze({ lang, t, tables });
})();
