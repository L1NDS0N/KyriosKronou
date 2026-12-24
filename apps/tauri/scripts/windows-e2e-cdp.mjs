// Dirige a janela de verdade (WebView2) pela porta de depuração:
//   node windows-e2e-cdp.mjs <porta> text
//   node windows-e2e-cdp.mjs <porta> click "<rótulo exato>"
//   node windows-e2e-cdp.mjs <porta> wait "<texto>" [segundos]
//   node windows-e2e-cdp.mjs <porta> eval "<js>"
const [port, op, arg = '', secs = '30'] = process.argv.slice(2);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function target() {
  for (let i = 0; i < 60; i++) {
    try {
      const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
      const page = list.find((t) => t.type === 'page');
      if (page) return page.webSocketDebuggerUrl;
    } catch { /* a janela ainda está abrindo */ }
    await sleep(1000);
  }
  throw new Error('janela não abriu a porta de depuração');
}

const ws = new WebSocket(await target());
await new Promise((ok, no) => { ws.onopen = ok; ws.onerror = () => no(new Error('ws')); });
let id = 0;
const evaluate = (expression) => new Promise((ok, no) => {
  const me = ++id;
  const on = (m) => {
    const r = JSON.parse(m.data);
    if (r.id !== me) return;
    ws.removeEventListener('message', on);
    if (r.result?.exceptionDetails) no(new Error(r.result.exceptionDetails.exception?.description ?? 'erro na página'));
    else ok(r.result?.result?.value);
  };
  ws.addEventListener('message', on);
  ws.send(JSON.stringify({ id: me, method: 'Runtime.evaluate', params: { expression, awaitPromise: true, returnByValue: true } }));
});

// Logo ao abrir, a página ainda não tem corpo.
const TEXT = 'document.body?.innerText ?? ""';
let code = 0;
if (op === 'text') console.log(await evaluate(TEXT));
else if (op === 'eval') console.log(JSON.stringify(await evaluate(arg)));
else if (op === 'click') {
  const ok = await evaluate(`(() => { const b = [...document.querySelectorAll('button,a')].find((e) => e.innerText.trim() === ${JSON.stringify(arg)} && !e.disabled); b?.click(); return !!b; })()`);
  if (!ok) { console.error(`sem botão "${arg}"`); code = 1; }
} else if (op === 'wait') {
  let seen = '';
  code = 1;
  for (let i = 0; i < Number(secs) * 2 && code; i++) {
    seen = (await evaluate(TEXT)) ?? '';
    if (seen.includes(arg)) code = 0;
    else await sleep(500);
  }
  if (code) console.error(`não apareceu "${arg}"; na tela:\n${seen}`);
}
ws.close();
process.exit(code);
