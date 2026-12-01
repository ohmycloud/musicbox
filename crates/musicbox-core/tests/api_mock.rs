use netease_musicbox_core::{AppPaths, Config, NetEaseApi};
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn test_api_weapi_search_and_toplist_with_wiremock() {
    let server = MockServer::start().await;

    Mock::given(method("GET"))
        .and(path("/api/toplist"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "code": 200,
            "list": [
                {"id": 19723756, "name": "飙升榜"},
                {"id": 3779629, "name": "新歌榜"}
            ]
        })))
        .mount(&server)
        .await;

    Mock::given(method("POST"))
        .and(path("/weapi/search/get"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "code": 200,
            "result": {
                "artists": [
                    {"id": 6452, "name": "周杰伦", "alias": ["Jay Chou"]}
                ]
            }
        })))
        .mount(&server)
        .await;

    let dir = tempfile::tempdir().unwrap();
    let paths = AppPaths::from_root(dir.path());
    let cfg = Config::load(&paths).unwrap();
    let api = NetEaseApi::with_base_urls(paths, cfg, server.uri(), server.uri()).unwrap();

    let charts = api.fetch_toplists().await;
    assert_eq!(charts.len(), 2);
    assert_eq!(charts[0].name, "飙升榜");
    assert_eq!(charts[0].id, 19723756);

    let search = api.search("周杰伦", 100, 0, 10).await;
    let artists = NetEaseApi::dig_artists(search["artists"].as_array().unwrap());
    assert_eq!(artists.len(), 1);
    assert_eq!(artists[0].artist_id, 6452);
    assert_eq!(artists[0].artists_name, "周杰伦");
    assert_eq!(artists[0].alias, "Jay Chou");
}
