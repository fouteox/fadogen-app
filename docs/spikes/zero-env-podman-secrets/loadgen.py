import sys, time, json, threading, collections
import urllib.request, urllib.error
URL="http://127.0.0.1:9000/probe"
dur=float(sys.argv[1]); out=sys.argv[2]
res=collections.Counter(); names=collections.Counter(); lock=threading.Lock(); stop=time.time()+dur
def worker(reuse):
    op=urllib.request.build_opener()
    while time.time()<stop:
        try:
            with op.open(URL, timeout=5) as r:
                d=json.loads(r.read())
                with lock: res["ok"]+=1; names[d["app_name"]]+=1
        except Exception:
            # tout client HTTP conforme rejoue une fois sur connexion neuve
            try:
                with urllib.request.build_opener().open(URL, timeout=5) as r:
                    d=json.loads(r.read())
                    with lock: res["recuperee"]+=1; names[d["app_name"]]+=1
            except Exception:
                with lock: res["perte_dure"]+=1
        time.sleep(0.02)
ts=[threading.Thread(target=worker,args=(i<4,)) for i in range(6)]
[t.start() for t in ts]; [t.join() for t in ts]
open(out,"w").write(json.dumps({"resultats":dict(res),"valeurs_servies":dict(names)},indent=2))
print(json.dumps({"resultats":dict(res),"valeurs_servies":dict(names)},indent=2))
