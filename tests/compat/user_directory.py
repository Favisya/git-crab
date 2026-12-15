"""Compare ordinary token and anonymous access, exact lookup and public fields using the v4 users API."""
import argparse
import json
import os
from pathlib import Path
import tempfile
from urllib.parse import quote

from run import server, smoke


def exercise(base,login,token):
    def fetch(query,auth=True):
        return smoke.api(base,"/api/v4/users"+query,"Bearer "+token if auth else None)
    assert fetch("?per_page=1",False)[0]==403
    status,body=fetch("?username="+quote(login.upper()))
    assert status==200
    rows=json.loads(body)
    assert len(rows)==1 and rows[0]["username"]==login
    assert set(rows[0])=={"id","username","name","state","locked","avatar_url","web_url","public_email"}
    status,body=fetch("?username="+quote(login+"-missing-for-this-test"))
    assert status==200 and json.loads(body)==[]
    status,body=fetch("?search="+quote(login[1:]))
    assert status==200 and any(row["username"]==login for row in json.loads(body))
    assert fetch("?per_page=1&order_by=username&sort=asc")[0]==200
    assert fetch("?username="+quote(login)+"&blocked=true")[1].strip()==b"[]"


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="account-directory-") as tmp:
        env=os.environ.copy()
        with server(Path(tmp),env,args.base) as (base,login,token):
            exercise(base,login,token)
    print("PASS: anonymous directory denied, exact case-insensitive lookup, unknown user, search, paging and public fields")
