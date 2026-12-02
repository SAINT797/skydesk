#!/usr/bin/env bash
# OPTIONAL, heavy: LLM security tools. Run only if you have disk to spare (torch alone is ~1 GB even on CPU).
set -u
mkdir -p ~/ai-lab && cd ~/ai-lab
python3 -m venv venv && . venv/bin/activate
pip install --upgrade pip
pip install torch --index-url https://download.pytorch.org/whl/cpu   # CPU-only build, much smaller
pip install garak giskard jupyterlab
npm install -g promptfoo || echo "promptfoo failed"                   # JavaScript LLM red-team tool
git clone --depth 1 https://github.com/WithSecureLabs/damn-vulnerable-llm-agent 2>/dev/null || true
echo "Optional: Ollama (CPU only, small models):  curl -fsSL https://ollama.com/install.sh | sh  &&  ollama pull llama3.2:1b"
echo "Activate later with:  source ~/ai-lab/venv/bin/activate"
