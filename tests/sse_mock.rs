use futures_util::StreamExt;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use ask::client::{ApiClient, ChatMessage, StreamEvent};

#[tokio::test]
async fn streams_chat_completions() {
    let server = MockServer::start().await;

    let sse = "\
data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n\
data: {\"choices\":[{\"delta\":{\"content\":\" there\"}}]}\n\n\
data: {\"choices\":[],\"usage\":{\"prompt_tokens\":1,\"completion_tokens\":2,\"total_tokens\":3}}\n\n\
data: [DONE]\n\n";

    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("content-type", "text/event-stream")
                .set_body_string(sse),
        )
        .mount(&server)
        .await;

    let client = ApiClient::new(&format!("{}/v1", server.uri()), "test-token");
    let messages = vec![ChatMessage::user("hello")];
    let mut stream = client.stream_chat("test-model", &messages).await.unwrap();

    let mut text = String::new();
    let mut saw_usage = false;
    while let Some(ev) = stream.next().await {
        match ev.unwrap() {
            StreamEvent::Delta(d) => text.push_str(&d),
            StreamEvent::Usage(u) => {
                assert_eq!(u.total_tokens, 3);
                saw_usage = true;
            }
            StreamEvent::Done => break,
        }
    }

    assert_eq!(text, "Hi there");
    assert!(saw_usage);
}

#[tokio::test]
async fn list_models_ok() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/models"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "data": [
                {"id": "b-model"},
                {"id": "a-model"}
            ]
        })))
        .mount(&server)
        .await;

    let client = ApiClient::new(&format!("{}/v1", server.uri()), "tok");
    let models = client.list_models().await.unwrap();
    assert_eq!(models, vec!["a-model".to_string(), "b-model".to_string()]);
}
