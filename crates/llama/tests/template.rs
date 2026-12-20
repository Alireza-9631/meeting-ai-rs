//! The start of the answer when the model's template turns thinking off.

use llama::answer_start;

#[test]
fn qwen35_answers_after_an_empty_thinking_block() {
    // the end of Qwen3.5-9B's template (as stored in the GGUF file)
    let qwen35 = r"{%- if add_generation_prompt %}
    {{- '<|im_start|>assistant\n' }}
    {%- if enable_thinking is defined and enable_thinking is true %}
        {{- '<think>\n' }}
    {%- else %}
        {{- '<think>\n\n</think>\n\n' }}
    {%- endif %}
{%- endif %}";
    assert_eq!(answer_start(qwen35), "<think>\n\n</think>\n\n");
}

#[test]
fn other_templates_add_nothing() {
    let chatml = "{% for m in messages %}<|im_start|>{{ m.role }}\n{{ m.content }}<|im_end|>\n{% endfor %}<|im_start|>assistant\n";
    assert_eq!(answer_start(chatml), "");
    assert_eq!(answer_start(""), "");
    // a template that only mentions <think> (strips it from history) has no switch
    assert_eq!(answer_start("{{ content.split('</think>')[-1] }}"), "");
    // a switch with no thinking block to write
    assert_eq!(answer_start("{% if enable_thinking %}{{ '/think' }}{% endif %}"), "");
}
