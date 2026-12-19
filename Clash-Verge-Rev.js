// Clash Verge Rev | 在目标订阅的“扩展脚本”里编辑自己的副本。填好密码以后不要分享。
// 仅支持含 proxies 节点列表的订阅。先选定一个可用的 VPN 节点，再验证实际出口。
// 留空的线路不启用。可选类型 socks5、http。双引号和反斜杠需写为 \" 和 \\。
function main(config) {
  const isp = {type:"socks5", server:"", port:0, username:"", password:""};
  const home = {type:"http", server:"", port:0, username:"", password:""};
  const first = "AI · 前置节点", mainGroup = "AI · 默认", downloads = "AI · 下载";
  const proxies = config.proxies || [];
  const groups = config["proxy-groups"] || [];
  const oldRules = config.rules || [];
  const vpn = proxies.filter(p => ["ss","ssr","anytls","trojan","vmess","vless","hysteria","hysteria2","tuic","wireguard","snell"].includes(p.type)
    && !p["dialer-proxy"] && p.name && !/^(DIRECT|REJECT|REJECT-DROP|GLOBAL|PASS|COMPATIBLE)$/i.test(p.name)).map(p => p.name);
  const clientNames = vpn.filter(name => name.includes("客户端"));
  const clientGroup = "WMSXWD · 客户端";
  if (!vpn.length || !Array.isArray(oldRules) || !oldRules.length)
    throw new Error("请使用含顶层节点和 rules 的订阅。仅有 proxy-providers 的配置不适用。");
  const exits = [];
  function add(name,p) {
    if (!p.server) return;
    if (!["socks5","http"].includes(p.type) || !Number.isInteger(p.port) || p.port<1 || p.port>65535 ||
        !/^[a-z0-9.-]+$/i.test(p.server) || /^(localhost$|127\.|0\.|10\.|192\.168\.|169\.254\.|172\.(1[6-9]|2[0-9]|3[01])\.)/i.test(p.server))
      throw new Error("请检查 "+name+" 的类型、服务器和端口。");
    exits.push({name:name,type:p.type,server:p.server,port:p.port,username:p.username,password:p.password,
      udp:false,"dialer-proxy":first});
  }
  add("AI · ISP",isp);
  add("AI · 住宅",home);
  if (!exits.length) throw new Error("请先在脚本开头配置自己的 ISP 或住宅，尚未应用。");
  const names=exits.map(p=>p.name);
  const services=[
    ["OpenAI / ChatGPT",["openai.com","chatgpt.com","oaiusercontent.com","oaistatic.com","oaistatsig.com","sora.com","chat.com","searchgpt.com","cdn.openaimerge.com","chatgpt.livekit.cloud","openai.com.cdn.cloudflare.net"]],
    ["Anthropic / Claude",["anthropic.com","claude.ai","claude.com","claudeusercontent.com","claudeassets.com","claude.app","claude.dev","claude.site","claude.new","claudemcpcontent.com","claudemcpclient.com"]],
    ["Google Gemini / AI Studio",["gemini.google.com","aistudio.google.com","generativelanguage.googleapis.com","ai.google.dev","gemini.google","gemini.gstatic.com","geminiweb-pa.clients6.google.com","geminiweb-pa.clients.google.com","alkalicore-pa.clients.google.com","alkalicore-pa.clients6.google.com","alkalimakersuite-pa.clients.google.com","alkalimakersuite-pa.clients6.google.com","webchannel-alkalimakersuite-pa.clients.google.com","webchannel-alkalimakersuite-pa.clients6.google.com","appsgenaiserver-pa.clients.google.com","appsgenaiserver-pa.clients6.google.com","appsgenaiserver-pa.googleapis.com","generativeai.google","makersuite.google.com","ai.studio","cloudaicompanion.googleapis.com","cloudcode-pa.googleapis.com","daily-cloudcode-pa.googleapis.com","notebooklm.google.com","notebooklm.google","notebooklm.googleapis.com","notebooklm-pa.googleapis.com","labstailwind.pa.googleapis.com","antigravity.google","antigravity.google.com","antigravity.static.usercontent.goog","antigravity-pa.googleapis.com","antigravity.googleapis.com","aisandbox-pa.googleapis.com","labs.google","labs.google.com","flow.google","flow.google.com","deepmind.google","deepmind.com","aicode.googleapis.com","jules.google.com","jules.google"]],
    ["Microsoft Copilot",["copilot.microsoft.com","copilot.cloud.microsoft"]],
    ["Perplexity",["perplexity.ai","perplexity.com","pplx.ai"]],
    ["xAI / Grok",["x.ai","grok.com","grok.x.com"]],
    ["Mistral / Le Chat",["mistral.ai"]],
    ["Hugging Face",["huggingface.co","hf.co"]],
    ["Midjourney",["midjourney.com"]],
    ["GitHub Copilot",["githubcopilot.com","copilot-proxy.githubusercontent.com","copilot-api.github.com","copilot-workspace.githubnext.com","production-copilot-host-westus.webpubsub.azure.com"]],
    ["Cursor",["cursor.com","cursor.sh","cursorapi.com","cursorvm.com","cursor-cdn.com"]],
    ["Poe",["poe.com"]],
    ["Character.AI",["character.ai"]],
    ["You.com",["you.com"]],
    ["Ideogram",["ideogram.ai"]],
    ["ElevenLabs",["elevenlabs.io","elevenlabs.com","elevenlabsusercontent.com"]],
    ["Suno",["suno.com","suno.ai"]],
    ["Runway",["runwayml.com"]],
    ["Groq",["groq.com"]],
    ["Windsurf",["windsurf.com","codeium.com"]],
    ["JetBrains AI",["jetbrains.ai","grazie.ai","grazie.aws.intellij.net"]]
  ];
  const exceptions=["download.openai.com","downloads.openai.com","desktop-release.openai.com","download.chatgpt.com","downloads.chatgpt.com","downloads.claude.ai","downloads.claude.com","download.claude.ai","download.cursor.com","downloads.cursor.com","download.cursor.sh","downloads.cursor.sh","download.windsurf.com","downloads.windsurf.com","cdn-lfs.huggingface.co","cdn-lfs.hf.co","cdn-lfs-us-1.hf.co","cdn-lfs-eu-1.hf.co","xethub.hf.co","releases.claude.com","cursor-cdn.com","cdn.midjourney.com","cdn.openai.com","videos.openai.com","assets.grok.com","poecdn.net","cdn.hf.co","dl.google.com","dl.l.google.com"];
  const selectors=[], rules=[];
  function select(name,choices) { selectors.push({name:name,type:"select",proxies:choices}); }
  function route(type,host,target) {
    // 出口不支持 UDP 时阻止继续向后匹配。
    rules.push(type+","+host+","+target, type+","+host+",REJECT");
  }
  if (clientNames.length) select(clientGroup,clientNames);
  select(first,(clientNames.length ? [clientGroup] : []).concat(vpn));
  select(mainGroup,(clientNames.length ? [clientGroup] : []).concat(names,[first]));
  select(downloads,[first].concat(clientNames.length ? [clientGroup] : [],vpn));
  exceptions.forEach(host=>route("DOMAIN-SUFFIX",host,downloads));
  services.forEach(pair=>{
    const name="AI · "+pair[0];
    select(name,[mainGroup,first].concat(clientNames.length ? [clientGroup] : [],names));
    pair[1].forEach(host=>route("DOMAIN-SUFFIX",host,name));
  });
  const claimed=names.concat(selectors.map(g=>g.name));
  if(proxies.concat(groups).some(p=>claimed.includes(p.name)) ||
     Object.keys(config["proxy-providers"]||{}).some(n=>claimed.includes(n)))
    throw new Error("AI 策略名冲突，检查脚本是否重复启用。");
  // 防止原有“包含所有节点”的自动选择组把 ISP 当作普通 VPN。
  for (const g of groups) if(g["include-all"] || g["include-all-proxies"]) {
    const exclude="^AI · (ISP|住宅)$";
    g["exclude-filter"]=g["exclude-filter"] ? "("+g["exclude-filter"]+")|"+exclude : exclude;
  }
  config.proxies=proxies.concat(exits);
  config["proxy-groups"]=groups.concat(selectors);
  config.rules=rules.concat(oldRules);
  return config;
}
