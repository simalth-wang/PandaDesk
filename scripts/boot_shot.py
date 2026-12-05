import sys, time, os
sys.path.insert(0,'scripts')
from shots_round2 import B
for i, delay in enumerate((2.2, 2.5, 2.8, 3.1)):
    os.environ['PDPORT']=str(9530+i)
    import importlib, shots_round2; importlib.reload(shots_round2)
    from shots_round2 import B
    b=B(fresh=True)
    time.sleep(delay)
    name=f'_boot{i}.png'
    b.shot(name)
    b.close()
