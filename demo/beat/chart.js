const chart = {
  "bpm": 128,
  "steps": [
    "........L...R...",
    "L.R.L.R.LL.RL.R.",
    "L..RL.X.R.R.L.RL",
    "R.L.RR.LR.L.x.R.",
    "LLRRLR.xRRL.R.L.",
    "L.RLR.LRL.XRL.R.",
    "LRLRLRLRRLRLRLRL",
    "L..............."
  ],
  "model": "coba-150m-ternary-onnx-cpu",
  "question": {
    "type": "choice",
    "instructions": "Choose the matching pad, or wait for a valid beat.",
    "criteria": {
      "left": "Red note",
      "right": "Blue note",
      "wait": "Bomb or empty"
    }
  }
};
