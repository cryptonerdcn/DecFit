"""Fixed Kev Torch FP32 CPU bridge. Preserve each request's upstream row shape."""
import argparse,contextlib,json,os,sys
from pathlib import Path
import torch
from kev.api import SystemOneRequest,to_record,to_answers,output_tokens
from kev.checkpoint import Checkpoint,LoadOptions
BASE='Qwen/Qwen3.5-0.8B-Base'
REVISION='dc7cdfe2ee4154fa7e30f5b51ca41bfa40174e68'
MAX_BATCH=8

def emit(value):
    print(json.dumps(value,ensure_ascii=False,allow_nan=False,separators=(',',':')),flush=True)

def main():
    p=argparse.ArgumentParser();p.add_argument('--model-root',required=True,type=Path);p.add_argument('--model-id',required=True);a=p.parse_args()
    torch.set_num_threads(int(os.environ.get('DECFIT_CPU_THREADS','4')));torch.set_num_interop_threads(1)
    with contextlib.redirect_stdout(sys.stderr):
        ck=Checkpoint(str(a.model_root/'checkpoint'))
        if ck.meta.base!=BASE or ck.meta.base_revision!=REVISION or ck.full or ck.meta.option_isolation or ck.meta.special_embeddings:raise ValueError('Kev fixed checkpoint contract differs')
        ck.meta.base=str(a.model_root/'base');ck.meta.base_revision=None
        tok,model=ck.load('cpu',LoadOptions(dtype=torch.float32,merge=True,attn='eager',backend='torch',cuda_graphs=False,fused=False))
        tensors=list(model.lm.parameters())+list(model.head.parameters())+list(model.lm.buffers())+list(model.head.buffers())
        if model.backend!='torch' or not model.hybrid or any(x.device.type!='cpu' or (x.is_floating_point() and x.dtype!=torch.float32) for x in tensors):raise RuntimeError('Kev parameters/buffers must be CPU FP32')
    emit({'ready':True,'model':a.model_id,'device':'cpu','backbone_device':'cpu','head_device':'cpu','base':BASE,'base_revision':REVISION,'backbone_dtype':'float32','head_shape':list(model.head.q.weight.shape),'batch_protocol':1,'batch_mode':'independent-graphs','max_batch_requests':MAX_BATCH,'row_pass_token_budget':16384})
    for line in sys.stdin:
        try:
            payload=json.loads(line);batch=payload.get('batch',[payload])
            if not isinstance(batch,list) or not 1<=len(batch)<=MAX_BATCH:raise ValueError('batch must contain 1..8 requests')
            results=[];executed={};unique=0
            for req in batch:
                try:
                    if req.get('model') not in (None,a.model_id):raise ValueError('request selects a model that is not loaded')
                    req=dict(req,model=a.model_id)
                    with contextlib.redirect_stdout(sys.stderr):
                        record,meta=to_record(SystemOneRequest.model_validate(req));enc=model.encode(tok,record,max_state=3072,max_branch=4096,strict=True)
                        # Full encoding, including positions and row metadata, is required for reuse.
                        key=json.dumps(enc,sort_keys=True,separators=(',',':'),allow_nan=False)
                        if key in executed:probs=executed[key]
                        else:
                            with torch.inference_mode():probs=model.probs(enc)
                            if any(x.device.type!='cpu' or not torch.isfinite(x).all() for x in probs):raise RuntimeError('Kev output must be finite CPU tensors')
                            executed[key]=probs;unique+=1
                        answers=to_answers(probs,meta)
                    results.append({'ok':{'model':a.model_id,'answers':answers,'usage':{'input_tokens':len(enc['ids']),'output_tokens':output_tokens(tok,answers)}}})
                except Exception as e:
                    results.append({'error':str(e),'kind':'invalid_request' if isinstance(e,ValueError) else 'runtime_unavailable'})
            if 'batch' in payload:emit({'batch':results,'batch_metrics':{'requests':len(batch),'unique_executions':unique}})
            else:emit(results[0])
        except Exception as e:emit({'error':str(e),'kind':'invalid_request' if isinstance(e,ValueError) else 'runtime_unavailable'})
if __name__=='__main__':main()
