import os, subprocess, sys

DETACHED_PROCESS = 0x00000008
CREATE_NEW_PROCESS_GROUP = 0x00000200

d = None
for x in os.listdir('D:/workspace'):
    if x.startswith('hermitix-twin') and os.path.exists('D:/workspace/' + x + '/target/release/hermitix-twin.exe'):
        d = x
        break
if d is None:
    print('MISSING release build')
    sys.exit(1)
exe = 'D:/workspace/' + d + '/target/release/hermitix-twin.exe'
if not os.path.exists(exe):
    print('MISSING', exe)
    sys.exit(1)
p = subprocess.Popen([exe], creationflags=DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                     cwd=os.path.dirname(exe))
print('pid', p.pid)