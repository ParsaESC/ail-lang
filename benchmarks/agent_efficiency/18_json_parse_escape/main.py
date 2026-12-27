import json
doc = '{"name":"ail","score":99}'
d = json.loads(doc)
esc = json.dumps('a"b')[1:-1]
print(f"valid=1 name={d['name']} score={d['score']} esc={esc}")
