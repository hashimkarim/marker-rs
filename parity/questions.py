"""Compare what two runs asked a stand-in server, in any order.

  python parity/questions.py <reference.questions> <port.questions>
"""
import json
import sys
from collections import Counter

a, b = (Counter(json.load(open(p))) for p in sys.argv[1:])
print(f"questions: {sum(a.values())} by Python, {sum(b.values())} by the port, {sum((a & b).values())} the same")
for side, extra in (("Python", a - b), ("port", b - a)):
    for question in sorted(extra)[:3]:
        print(f"only {side}: {question[:600]}")
sys.exit(a != b or not a)
