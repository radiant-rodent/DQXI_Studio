# steps limit -> one or two app starts like a new user's, pictures joined into nu.png
import os,sys,time,glob,shutil,subprocess
sys.path.insert(0, os.getcwd())  # start it in the project folder
S=os.path.dirname(os.path.abspath(__file__)); N=S+r'\nu'; steps,limit,want=sys.argv[1],float(sys.argv[2]),sys.argv[3] if len(sys.argv)>3 else ''
from tools.emu import headless as H
for k in list(os.environ):
    if k.startswith(('DQXI_','DQ11_')): del os.environ[k]
W=os.environ['SystemRoot']
os.environ.update(PATH=W+r'\System32;'+W, USERPROFILE=N+r'\home', APPDATA=N+r'\roaming', LOCALAPPDATA=N+r'\local', TEMP=N+r'\tmp', TMP=N+r'\tmp', DQXI_SHOTS=N+r'\shots', DQXI_SHOT_STEPS=steps, DQXI_NO_UPDATE_CHECK='1')
shutil.rmtree(N+r'\shots',ignore_errors=True)
alive=lambda: 'DQXI-Studio-nutest.exe' in subprocess.run([W+r'\System32\tasklist.exe','/FI','IMAGENAME eq DQXI-Studio-nutest.exe'],capture_output=True,text=True).stdout
p=H._HiddenPopen([N+r'\Downloads\DQXI-Studio-nutest.exe'],cwd=N+r'\Downloads'); t=time.time(); time.sleep(1)
q=None
while (p.poll() is None or alive()) and time.time()-t<limit:
    if q is None and p.poll() is not None: q=time.time()
    time.sleep(.2)
print('left running after the window closed:', round(time.time()-(q or time.time()),1),'s')
print('ended',p.poll(),'still running' if alive() else 'closed',round(time.time()-t,1))
if alive(): subprocess.run([W+r'\System32\taskkill.exe','/F','/IM','DQXI-Studio-nutest.exe'],capture_output=True)
from PIL import Image
f=sorted(glob.glob(N+r'\shots\*.png'))+sorted(glob.glob(N+r'\shots\next\*.png')); f=[f[int(i)] for i in want.split(',') if int(i)<len(f)] if want else f
ims=[Image.open(x).convert('RGB') for x in f]; c=2 if len(ims)>1 else 1; o=Image.new('RGB',(1560*c,940*max(1,(len(ims)+c-1)//c)))
for i,m in enumerate(ims): o.paste(m,(i%c*1560,i//c*940))
o.thumbnail((2080,2080)); o.save(S+r'\nu.png'); print(len(f),o.size)
for x in glob.glob(N+r'\tmp\*crash*'): print(open(x,encoding='utf8',errors='replace').read()[:1500])
