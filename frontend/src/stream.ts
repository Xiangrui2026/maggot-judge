/** Progress intentionally excludes model text and private reasoning. */
export interface Pulse {
  phase: 'waiting' | 'thinking' | 'defaulted' | 'nonstream' | 'receiving' | 'received';
  stream: boolean;
  time: number;
  bytes: number;
}

export function describePulse(p: Pulse) {
  if (p.phase === 'waiting') return '等待模型响应';
  if (p.phase === 'thinking') return '模型正在思考';
  if (p.phase === 'defaulted') return '接口不支持此强度，改用模型默认设置';
  if (p.phase === 'nonstream') return '接口不支持流式输出，等待完整回复';
  if (!p.stream) return '收到兼容响应';
  return p.phase === 'receiving' ? '正在流式接收' : '本次流式响应已结束';
}

export interface Update<T> {
  started?: boolean;
  pulse?: Pulse;
  result?: T;
  status?: number;
  error?: string;
}

/** Native EventSource covers GET subscriptions. This decoder is for a single
 * POST with a JSON body. A failed preview must never be resubmitted implicitly.
 */
export async function* updates<T>(response: Response): AsyncGenerator<Update<T>> {
  if (!response.body) throw new Error('无法接收核算结果，请重新核算');
  const reader = response.body.getReader();
  const decoder = new TextDecoder('utf-8', { fatal: true });
  let lines = '';
  try {
    while (true) {
      const next = await reader.read();
      if (next.done) break;
      lines += decoder.decode(next.value, { stream: true });
      if (lines.length > 1024 * 1024) throw new Error('单次核算结果过大');
      let end: RegExpExecArray | null;
      while ((end = /\r?\n\r?\n/.exec(lines))) {
        const block = lines.slice(0, end.index);
        lines = lines.slice(end.index + end[0].length);
        const data = block
          .split(/\r?\n/)
          .filter((line) => line.startsWith('data:'))
          .map((line) => line.slice(5).trimStart())
          .join('\n');
        if (data) yield JSON.parse(data) as Update<T>;
      }
    }
  } catch {
    throw new Error('核算连接中断，请重试。成绩尚未登记。');
  } finally {
    await reader.cancel().catch(() => {});
    reader.releaseLock();
  }
}
