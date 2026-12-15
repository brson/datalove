// Prism.js language definition for Datalove.
// Keep in step with datalove-mode.el.
Prism.languages.datalove = {
    'comment': [
        /\/\/.*/,
        /\/\*[\s\S]*?\*\//
    ],
    'string': /"(?:[^"\\]|\\.)*"/,
    // `#2024-06-19T14:30:00Z`, `#14:30:00`, `#-PT0.5S`: a `#` and the run of
    // glued words, `-`, `+`, `:` and `.` after it, as the reader takes them.
    // A map's `->` is a token of its own, so it ends the literal.
    'temporal': {
        pattern: /#(?=[-+]?[0-9P])(?:[\w:.+]|-(?!>))+/,
        inside: {
            // The sigil and the letters that mark the fields: `P`, `T`, the
            // duration units and `Z`.
            'temporal-mark': /^#|[A-Za-z]/
        }
    },
    'number': /\b0x[0-9a-fA-F]+\b|\b\d+(?:\.\d+)?(?:[eE][+-]?\d+)?\b/,
    // The path in `require module lib/pkg/module` and `require data
    // lib/pkg/name`, so its slashes are not read as division.
    'module-path': {
        pattern: /(\brequire\s+(?:module|data)\s+)[A-Za-z_]\w*\/[A-Za-z_]\w*\/[A-Za-z_]\w*/,
        lookbehind: true
    },
    // The name a `fun` defines, which a generic one's `[T]` keeps from
    // being read as a call. Before the keywords, which would split `fun`
    // off from it.
    'function-definition': {
        pattern: /(\bfun[ \t]+)[A-Za-z_]\w*/,
        lookbehind: true,
        alias: 'function'
    },
    'boolean':/\b(?:true|false)\b/,
    'variant': /\b(?:ok|er|some|none)\b/,
    // The bound a type parameter is given: `where { T is ord, }`.
    'bound-name': {
        pattern: /(\bis\s+)(?:float|fixedint|ord)\b/,
        lookbehind: true,
        alias: 'type-name'
    },
    'type-name': /\b(?:bool|u8|u16|u32|u64|i8|i16|i32|i64|index|offset|int|f32|f64|string|date|time|datetime|timestamp|duration|span|data|error|atom|term|enum|rec)\b/,
    'keyword': /\b(?:let|var|const|set|call|ret|require|module|import|rider|where|is|and|or|xor|not|icall|debuglog)\b/,
    'binding-modifier': /\b(?:ref|mut|out)\b/,
    'item-keyword': /\b(?:type|intrinsic|native|fun|inline|end\s+fun)\b/,
    'control-flow': /\b(?:if|else|end\s+if|loop|while|for|in|break|continue|end\s+loop|end\s+for|match|case|default|end\s+match)\b/,
    'function': /\b[a-z_][a-z0-9_]*(?=\s*\()/,
    // The earmuffed brackets before the operators, so that a `|` in one is
    // not read as part of a saturating operator.
    'brace-table': /\{\||\|\}/,
    'brace-tensor': /\[\||\|\]/,
    // A map's `->`, before `-` and `>` can be read as operators.
    'arrow': {
        pattern: /->/,
        alias: 'punctuation'
    },
    // Each family with its compound assignment, as `+!=`, before the
    // comparisons, which would otherwise take the `!=` out of it. The
    // postfix `!` and `?` leave a following `=` to `!=`.
    'op-result': /[+\-*\/]!=?|!(?!=)/,
    'op-option': /[+\-*\/]\?=?|\?/,
    // Wrapping and saturating arithmetic never fails, so it is coloured as
    // the bare operators are. There is no wrapping or saturating division.
    'op-wrapping': {
        pattern: /[+\-*]%=?/,
        alias: 'op-arith'
    },
    'op-saturating': {
        pattern: /[+\-*]\|=?/,
        alias: 'op-arith'
    },
    'op-assign': {
        pattern: /[+\-*\/]=(?!=)/,
        alias: 'op-arith'
    },
    'op-cmp': /<=|>=|==|!=|<|>/,
    'op-clone': /@/,
    'op-arith': /[+\-*\/]/,
    'brace-map': /%\{/,
    'brace-set': /#\{/,
    'brace-curly': /[{}]/,
    'brace-paren': /[()]/,
    'brace-square': /[\[\]]/,
    'type-hint-slash': /\//,
    'type-colon': /:/,
    'punctuation': /[;,]/
};
Prism.languages.datalit = Prism.languages.datalove;
Prism.languages.datafun = Prism.languages.datalove;
