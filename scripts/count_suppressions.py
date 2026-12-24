from pathlib import Path
import tree_sitter_rust,tree_sitter as ts
from collections import Counter
import re,subprocess,json
parser=ts.Parser(ts.Language(tree_sitter_rust.language()))
files=subprocess.check_output(['git','ls-files','*.rs'],text=True).splitlines()
def attrs(n,test=False):
    prior=False
    for item in n.named_children:
        if item.type in ['attribute_item','inner_attribute_item']:
            s=item.text.decode()
            if re.search(r'\b(allow|expect)\s*\(',s): yield item,test or prior
            if re.search(r'cfg\s*\(\s*test\s*\)',s): prior=True
        elif item.type not in ['line_comment','block_comment']:
            yield from attrs(item,test or prior)
            prior=False
for path in files:
    p=Path(path)
    buf=bytearray(p.read_bytes())
    root=parser.parse(bytes(buf)).root_node
    if root.has_error: print("PARSE",path)
    seen=set()
    for a,test in attrs(root):
        s=a.text.decode()
        cat=('vendor' if path.startswith('vendor/') else 'bench' if path.startswith('benchmarks/') or '/benches/' in path else 'tests' if test or '/tests/' in path or path.endswith('/tests.rs') or '/tests/' in path else 'examples' if '/examples/' in path else 'src' if path.startswith('crates/') else 'other')
        line=a.start_point.row+1
        seen.add(line)
        print('ATTR',json.dumps([path,line,cat,s]))
        if cat!='vendor' and path.startswith(('crates/','benchmarks/')):
            if 'cfg_attr' in s and s.count('(')>2:print('CONDITIONAL',path,line,s)
            replacement=(b'#!' if s.startswith('#!') else b'#')+b'[cfg(all(' + b'\n'*s.count('\n') + b'))]'
            buf[a.start_byte:a.end_byte]=replacement.ljust(len(a.text))
    for i,l in enumerate(bytes(buf).decode().splitlines(),1):
        if i not in seen and re.search(r'#\s*!?\s*\[.*\b(allow|expect)\s*\(',l):print('REVIEW',path,i,l[:180])
    if seen and path.startswith(('crates/','benchmarks/')):p.write_bytes(buf)
print('FILES',len(files))
