// Side-by-side diffs of two versions of a code example.
//
// In markdown, wrap the two fenced blocks in a `code-diff` div:
//
//     <div class="code-diff">
//
//     ```datalove
//     let a = 10
//     ```
//
//     ```datalove
//     let a = 100
//     ```
//
//     </div>
//
// The two blocks are replaced with columns whose lines are aligned,
// with removed, added and changed lines tinted, and the changed words
// within a changed line tinted more strongly. The columns are captioned
// "Before" and "After", or by the div's `data-before` and `data-after`.
// Without this script the blocks show one after the other.
//
// Load after Prism and the language definitions it highlights with.
// The columns carry no `language-` class, so `Prism.highlightAll` leaves
// them alone.
(function () {
    'use strict';

    // The longest common subsequence of `a` and `b`, as pairs of indexes.
    function lcs(a, b) {
        const n = a.length;
        const m = b.length;
        const len = Array.from({ length: n + 1 }, () => new Array(m + 1).fill(0));
        for (let i = n - 1; i >= 0; i--) {
            for (let j = m - 1; j >= 0; j--) {
                len[i][j] = a[i] === b[j]
                    ? len[i + 1][j + 1] + 1
                    : Math.max(len[i + 1][j], len[i][j + 1]);
            }
        }
        const pairs = [];
        let i = 0;
        let j = 0;
        while (i < n && j < m) {
            if (a[i] === b[j]) {
                pairs.push([i, j]);
                i++;
                j++;
            } else if (len[i + 1][j] >= len[i][j + 1]) {
                i++;
            } else {
                j++;
            }
        }
        return pairs;
    }

    // Rows of the two columns: each is `[before, after, kind]`, where a
    // missing side is `null` and kind is `same`, `changed`, `del` or `add`.
    // A run of removed lines followed by added lines pairs them up in order
    // as changed lines.
    function alignLines(before, after) {
        const rows = [];
        let i = 0;
        let j = 0;
        const flush = (iEnd, jEnd) => {
            while (i < iEnd && j < jEnd) {
                rows.push([before[i++], after[j++], 'changed']);
            }
            while (i < iEnd) {
                rows.push([before[i++], null, 'del']);
            }
            while (j < jEnd) {
                rows.push([null, after[j++], 'add']);
            }
        };
        for (const [bi, aj] of lcs(before, after)) {
            flush(bi, aj);
            rows.push([before[i++], after[j++], 'same']);
        }
        flush(before.length, after.length);
        return rows;
    }

    // The characters of `a` and `b` outside the words they share, as
    // booleans per character. Both are all false when the lines share no
    // words, since then the whole line is the change.
    function changedChars(a, b) {
        const words = (s) => s.match(/\w+|\s+|[^\w\s]/g) || [];
        const aw = words(a);
        const bw = words(b);
        const pairs = lcs(aw, bw);
        const marks = (ws, kept) => {
            const out = [];
            ws.forEach((w, k) => {
                for (let c = 0; c < w.length; c++) {
                    out.push(!kept.has(k));
                }
            });
            return out;
        };
        const sharesWords = pairs.some(([k]) => /\S/.test(aw[k]));
        if (!sharesWords) {
            return [new Array(a.length).fill(false), new Array(b.length).fill(false)];
        }
        return [
            marks(aw, new Set(pairs.map(([k]) => k))),
            marks(bw, new Set(pairs.map(([, k]) => k))),
        ];
    }

    function escapeHtml(s) {
        return s.replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
    }

    // Prism's tokens for a line, flattened to runs of text and their classes.
    function flatten(tokens, classes, out) {
        for (const t of tokens) {
            if (typeof t === 'string') {
                out.push([t, classes]);
                continue;
            }
            const alias = t.alias ? [].concat(t.alias) : [];
            const inner = classes.concat(['token', t.type], alias);
            flatten(typeof t.content === 'string' ? [t.content] : [].concat(t.content), inner, out);
        }
        return out;
    }

    // A line as highlighted HTML, with its changed characters marked.
    function lineHtml(text, grammar, changed) {
        let html = '';
        let pos = 0;
        for (const [run, classes] of flatten(Prism.tokenize(text, grammar), [], [])) {
            let start = 0;
            while (start < run.length) {
                const mark = changed[pos + start];
                let end = start + 1;
                while (end < run.length && changed[pos + end] === mark) {
                    end++;
                }
                let piece = escapeHtml(run.slice(start, end));
                if (classes.length > 0) {
                    piece = `<span class="${classes.join(' ')}">${piece}</span>`;
                }
                html += mark ? `<span class="diff-word">${piece}</span>` : piece;
                start = end;
            }
            pos += run.length;
        }
        // A space keeps an empty line one line tall.
        return html || ' ';
    }

    function column(label, lines) {
        const side = document.createElement('div');
        side.className = 'diff-side';
        const caption = document.createElement('div');
        caption.className = 'diff-label';
        caption.textContent = label;
        const pre = document.createElement('pre');
        const code = document.createElement('code');
        code.innerHTML = lines.join('');
        pre.appendChild(code);
        side.append(caption, pre);
        return side;
    }

    function render(container) {
        const blocks = container.querySelectorAll(':scope > pre > code');
        if (blocks.length !== 2) {
            throw new Error(`code-diff needs exactly two code blocks, found ${blocks.length}`);
        }
        const langClass = [...blocks[0].classList].find((c) => c.startsWith('language-'));
        const lang = langClass && langClass.slice('language-'.length);
        const grammar = lang && Prism.languages[lang];
        if (!grammar) {
            throw new Error(`code-diff has no Prism grammar for language ${lang}`);
        }

        const text = (code) => code.textContent.replace(/\n$/, '').split('\n');
        const rows = alignLines(text(blocks[0]), text(blocks[1]));

        const left = [];
        const right = [];
        const line = (kind, html) => `<span class="diff-line diff-${kind}">${html}</span>`;
        const filler = line('filler', ' ');
        for (const [b, a, kind] of rows) {
            const [bChanged, aChanged] = kind === 'changed'
                ? changedChars(b, a)
                : [new Array((b || '').length).fill(false), new Array((a || '').length).fill(false)];
            const leftKind = kind === 'changed' ? 'del' : kind;
            const rightKind = kind === 'changed' ? 'add' : kind;
            left.push(b === null ? filler : line(leftKind, lineHtml(b, grammar, bChanged)));
            right.push(a === null ? filler : line(rightKind, lineHtml(a, grammar, aChanged)));
        }

        container.replaceChildren(
            column(container.dataset.before || 'Before', left),
            column(container.dataset.after || 'After', right),
        );
        container.classList.add('diff-rendered');
    }

    document.querySelectorAll('.code-diff').forEach(render);
})();
