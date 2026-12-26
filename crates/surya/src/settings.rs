use pyext::env::{flag, number, var};

use crate::Result;

/// `surya.settings`: what a user can set in the environment.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The model that the server must offer.
    pub checkpoint: String,
    pub gguf_repo: String,
    pub gguf_model_file: String,
    pub gguf_mmproj_file: String,
    /// Model files to use instead of the released ones.
    pub gguf_local: Option<[String; 2]>,

    /// `vllm`, `llamacpp` or `mlx`; without it the machine decides.
    pub backend: Option<String>,
    /// A server that is already running.
    pub url: Option<String>,
    pub api_key: String,
    pub autostart: bool,
    /// Leaves the server running for later commands.
    pub keep_alive: bool,
    pub host: String,
    pub port: Option<u16>,
    /// Requests at a time; without it the backend decides.
    pub parallel: Option<usize>,
    pub ctx_per_slot: usize,
    pub ctx_size: Option<usize>,
    pub timeout: f64,
    pub startup_timeout: f64,
    pub logprobs: bool,
    /// Forces the layout into its JSON schema.
    pub guided_layout: bool,

    pub max_tokens_layout: usize,
    pub max_tokens_block: usize,
    pub max_tokens_full_page: usize,
    pub stop_strings: Option<String>,
    pub stop_token_ids: Option<String>,
    /// Reads a failed page again at rising temperatures before it is read
    /// block by block.
    pub full_page_regen: bool,

    pub vllm_image: String,
    /// `docker`, `podman`, or a path to either.
    pub container_runtime: Option<String>,
    pub vllm_gpus: String,
    pub vllm_gpu_type: String,
    pub vllm_dtype: String,
    pub vllm_max_model_len: usize,
    pub vllm_gpu_memory_utilization: f64,
    /// Speculative decoding; without it the checkpoint decides.
    pub vllm_enable_mtp: Option<bool>,
    pub vllm_mtp_tokens: usize,
    pub vllm_extra_args: Option<String>,
    pub docker_hf_cache: String,

    pub llama_binary: String,
    pub llama_ngl: i64,
    pub llama_no_mmproj_offload: bool,
    pub llama_special: bool,
    pub llama_extra_args: Option<String>,

    pub mlx_model: Option<String>,
    pub mlx_extra_args: Option<String>,
}

impl Settings {
    pub fn from_env() -> Result<Self> {
        let text = |name: &str, default: &str| var(name).unwrap_or_else(|| default.to_owned());
        let set = |name: &str| var(name).filter(|v| !v.is_empty());
        let count = |name: &str, default: usize| number(name).map(|n| n.unwrap_or(default));
        let float = |name: &str, default: f64| number(name).map(|n| n.unwrap_or(default));
        let on = |name: &str, default: bool| flag(name).map(|f| f.unwrap_or(default));
        let local = set("SURYA_GGUF_LOCAL_MODEL_PATH").zip(set("SURYA_GGUF_LOCAL_MMPROJ_PATH"));
        let key = set("SURYA_INFERENCE_API_KEY").or_else(|| set("VLLM_API_KEY"));
        Ok(Settings {
            checkpoint: text("SURYA_MODEL_CHECKPOINT", "datalab-to/surya-ocr-2.5"),
            gguf_repo: text("SURYA_GGUF_REPO", "datalab-to/surya-ocr-2.5-gguf"),
            gguf_model_file: text("SURYA_GGUF_MODEL_FILE", "surya-2.5.gguf"),
            gguf_mmproj_file: text("SURYA_GGUF_MMPROJ_FILE", "surya-2.5-mmproj.gguf"),
            gguf_local: local.map(|(model, mmproj)| [model, mmproj]),
            backend: set("SURYA_INFERENCE_BACKEND"),
            url: set("SURYA_INFERENCE_URL"),
            api_key: key.unwrap_or_else(|| "EMPTY".into()),
            autostart: on("SURYA_INFERENCE_AUTOSTART", true)?,
            keep_alive: on("SURYA_INFERENCE_KEEP_ALIVE", false)?,
            host: text("SURYA_INFERENCE_HOST", "127.0.0.1"),
            port: number("SURYA_INFERENCE_PORT")?.filter(|p| *p != 0),
            parallel: number("SURYA_INFERENCE_PARALLEL")?,
            ctx_per_slot: count("SURYA_INFERENCE_CTX_PER_SLOT", 12288)?,
            ctx_size: number("SURYA_INFERENCE_CTX_SIZE")?,
            timeout: float("SURYA_INFERENCE_TIMEOUT_SECONDS", 600.0)?,
            startup_timeout: float("SURYA_INFERENCE_STARTUP_TIMEOUT", 600.0)?,
            logprobs: on("SURYA_INFERENCE_LOGPROBS", true)?,
            guided_layout: on("SURYA_GUIDED_LAYOUT", true)?,
            max_tokens_layout: count("SURYA_MAX_TOKENS_LAYOUT", 3072)?,
            max_tokens_block: count("SURYA_MAX_TOKENS_BLOCK_CEILING", 8192)?,
            max_tokens_full_page: count("SURYA_MAX_TOKENS_FULL_PAGE", 12288)?,
            stop_strings: set("SURYA_STOP_STRINGS"),
            stop_token_ids: set("SURYA_STOP_TOKEN_IDS"),
            full_page_regen: on("SURYA_FULLPAGE_REGEN", false)?,
            vllm_image: text("VLLM_DOCKER_IMAGE", "vllm/vllm-openai:v0.25.1"),
            container_runtime: set("SURYA_CONTAINER_RUNTIME"),
            vllm_gpus: text("VLLM_GPUS", "0"),
            vllm_gpu_type: text("VLLM_GPU_TYPE", "4090"),
            vllm_dtype: text("VLLM_DTYPE", "bfloat16"),
            vllm_max_model_len: count("VLLM_MAX_MODEL_LEN", 24576)?,
            vllm_gpu_memory_utilization: float("VLLM_GPU_MEMORY_UTILIZATION", 0.85)?,
            vllm_enable_mtp: flag("VLLM_ENABLE_MTP")?,
            vllm_mtp_tokens: count("VLLM_MTP_TOKENS", 2)?,
            vllm_extra_args: var("VLLM_EXTRA_ARGS"),
            docker_hf_cache: text("DOCKER_HF_CACHE_PATH", "~/.cache/huggingface"),
            llama_binary: text("LLAMA_CPP_BINARY", "llama-server"),
            llama_ngl: number("LLAMA_CPP_NGL")?.unwrap_or(99),
            llama_no_mmproj_offload: on("LLAMA_CPP_NO_MMPROJ_OFFLOAD", false)?,
            llama_special: on("LLAMA_CPP_SPECIAL", true)?,
            llama_extra_args: var("LLAMA_CPP_EXTRA_ARGS"),
            mlx_model: set("SURYA_MLX_MODEL"),
            mlx_extra_args: var("MLX_VLM_EXTRA_ARGS"),
        })
    }
}
