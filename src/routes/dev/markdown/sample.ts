const fence = '```';

export const SAMPLE = `

# A modest heading

Body text with **bold**, *italic*, ~~struck~~ and \`inline code\`. A [link](https://example.com/docs "ignored title"), an autolink https://example.org/path and www.example.net.
A single line break stays a line break.

## Second level

### Third level

- First item
- Second item with a longer line that should wrap onto the next line when the column is narrow enough to need it
  - Nested item
    1. Ordered, nested twice
    2. Second
- Last item

3. Starts at three
4. Four

- [x] A finished task
- [ ] An open task

> A block quote, which reads quieter than the text around it.
> It can run over several lines.

---

| Tool | Purpose | Lines |
|:-----|:-------:|------:|
| marked | Parsing | 1 |
| shiki | Highlighting, from \`node_modules/.pnpm/shiki@4.6.0/node_modules/shiki/dist/langs/typescript.mjs/and/then/some/more\` | 2 |

${fence}ts
// A comment
export function greet(name: string): string {
	const greeting = \`Hello, \${name}\`;
	return greeting.length > 40 ? greeting.slice(0, 40) + '…' : greeting; // a long line that scrolls sideways rather than wrapping
}
${fence}

${fence}rust
fn main() {
    let v: Vec<u32> = (1..=3).collect();
    println!("{:?}", v);
}
${fence}

${fence}diff
- removed line
+ added line
${fence}

${fence}brainfuck
++++[>++++<-]>.
${fence}

${fence}
No language at all.
${fence}

## Hostile input

<script>alert('script')</script>

<img src="https://example.com/pixel.png" onerror="alert('img')">

Inline <b onmouseover="alert('b')">tag</b>, <iframe src="https://example.com"></iframe> and <form><input></form>.

<div style="position:fixed;inset:0;background:red">Covering div</div>

[javascript link](javascript:alert('js')), [data link](data:text/html,<b>x</b>), [file link](file:///etc/passwd) and [relative](/settings).

![tracking pixel](https://example.com/leak.png?secret=1) and ![bad image](javascript:alert(1)).

&lt;script&gt; written as entities.
`;
