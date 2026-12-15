"""Compare named package downloads with project discovery and independent registry switches on CE and Forge."""
import argparse
import os
from pathlib import Path
import tempfile
from urllib import request,error,parse
from uuid import uuid4

from run import api,server


def exercise(base,token):
    def get(path,method="GET",data=None,expected=200):
        status,result=api(base,token,path,method,data)
        assert status==expected,(path,status,expected)
        return result
    def raw(path,auth=False,write=False):
        req=request.Request(base+"/api/v4"+path,headers={"PRIVATE-TOKEN":token} if auth else {},
                            method="PUT" if write else "GET",data=b"bytes" if write else None)
        try:
            with request.urlopen(req,timeout=20) as r:return r.status,r.read()
        except error.HTTPError as e:return e.code,b""

    for visibility in ("private","public"):
        p=get("/projects","POST",{"name":"access-"+uuid4().hex[:12],"visibility":visibility},201)
        scope="/projects/"+str(p["id"])
        by_name="/projects/"+parse.quote(p["path_with_namespace"],safe="")
        suffix="/packages/generic/test/1/blob"
        assert p["packages_enabled"] and p["package_registry_access_level"]=="enabled"
        assert raw(scope+suffix,True,True)[0]==201
        package=get(scope+"/packages")[0]
        package_path=scope+"/packages/"+str(package["id"])
        file=get(package_path+"/package_files")[0]
        history=package_path+"/package_files/"+str(file["id"])+"/download"
        for level in ("private","disabled","public","enabled"):
            get(scope,"PUT",{"package_registry_access_level":level})
            current=get(scope)
            assert current["packages_enabled"] and current["package_registry_access_level"]==level
            expected_file=403 if visibility=="public" and level=="disabled" else 200 if visibility=="public" or level=="public" else 401
            expected_catalog=404 if visibility=="private" else 403 if level=="disabled" else 200
            for address in (scope,by_name):
                code,data=raw(address+suffix)
                assert code==expected_file,(visibility,level,address,code,expected_file)
                if code==200:assert data==b"bytes"
                assert raw(address+"/packages")[0]==expected_catalog,(level,address)
            assert raw(history)[0]==expected_catalog
            if visibility=="private":assert raw(scope)[0]==404
            expected_member=403 if level=="disabled" else 200
            assert raw(history,True)[0]==expected_member and raw(scope+suffix,True)[0]==expected_member
            assert raw(scope+suffix,True,True)[0]==(403 if level=="disabled" else 201)
        get(scope,"PUT",{"packages_enabled":False})
        current=get(scope)
        assert not current["packages_enabled"] and current["package_registry_access_level"]=="disabled"
        get(scope,"PUT",{"package_registry_access_level":"public"})
        assert raw(scope+suffix,True)[0]==403
        cur=get(scope)
        assert not cur["packages_enabled"] and cur["package_registry_access_level"]=="public"
        get(scope,"PUT",{"packages_enabled":True})
        cur=get(scope)
        assert cur["packages_enabled"] and cur["package_registry_access_level"]==visibility
    print("PASS: four registry feature levels on public and private projects, numeric and namespaced addresses, independent legacy toggle, project discovery and historical IDs")


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--base")
    args=parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="package-access-") as tmp:
        with server(Path(tmp),os.environ.copy(),args.base) as (base,user,token):
            exercise(base,token)
