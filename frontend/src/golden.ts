import type { Question } from './ui';

// Export only geometry and comparison digests, locally and on an explicit
// teacher action. Avoid serializing the exam, answer key or student records.
async function digest(value: string) {
  const bytes = new TextEncoder().encode(value.normalize('NFKC').replace(/\s+/g, ' ').trim());
  const hash = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
  return Array.from(hash, (b) => b.toString(16).padStart(2, '0')).join('');
}

export async function exportAnnotations(items: Question[]) {
  const questions = await Promise.all(
    items.map(async (q) => {
      const fields = [q.text, ...q.options];
      const pictures = (q.figures || []).map((f, index) => {
        const field = fields.findIndex((s) => s.includes('[[图' + (index + 1) + ']]'));
        if (field === -1) throw new Error('有配图尚未插入题干或选项，请先核对。');
        return { page: f.page, field, rect: [...f.rect] };
      });
      const text = fields.map((s) => s.replace(/\[\[图\d+\]\]/g, ' ')).join('\u001f');
      return {
        number: q.source_no?.trim() ? await digest(q.source_no) : null,
        stem: await digest(text),
        pictures,
      };
    })
  );
  const payload = JSON.stringify({ version: 1, questions }, null, 2);
  const url = URL.createObjectURL(new Blob([payload], { type: 'application/json' }));
  try {
    const link = document.createElement('a');
    link.href = url;
    link.download = 'annotations.json';
    link.click();
  } finally {
    setTimeout(() => URL.revokeObjectURL(url), 30000);
  }
}
