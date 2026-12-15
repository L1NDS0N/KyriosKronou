import { api } from '../api/client';

/** Erro não tratado na janela vai para o log do app (era o `renderer-error`
 *  do Electron): na máquina do cliente não há console aberto, e sem isto uma
 *  tela quebrada não deixa rastro para o diagnóstico. */
export function installRendererErrorLog(target: Window = window): () => void {
  // Um erro em laço (render que quebra a cada quadro) não pode inundar o log.
  let sent = 0;
  const report = (message: string, stack?: string, source?: string) => {
    if (sent >= 20) return;
    sent++;
    // Se o próprio registro falhar, não há a quem avisar: engolir evita um
    // `unhandledrejection` que chamaria este mesmo código de novo.
    api.logs.rendererError(message, stack, source).catch(() => undefined);
  };
  const onError = (e: ErrorEvent) => report(e.message || String(e.error), e.error instanceof Error ? e.error.stack : undefined, e.filename ? `${e.filename}:${e.lineno}:${e.colno}` : undefined);
  const onRejection = (e: PromiseRejectionEvent) => {
    const r: unknown = e.reason;
    report(r instanceof Error ? r.message : typeof r === 'string' ? r : JSON.stringify(r) ?? 'unhandledrejection', r instanceof Error ? r.stack : undefined, 'unhandledrejection');
  };
  target.addEventListener('error', onError);
  target.addEventListener('unhandledrejection', onRejection);
  return () => {
    target.removeEventListener('error', onError);
    target.removeEventListener('unhandledrejection', onRejection);
  };
}
