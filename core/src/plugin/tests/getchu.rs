use super::*;

const GETCHU_HOME: &str = "https://www.getchu.com/";
const GETCHU_DETAIL: &str = "https://www.getchu.com/item/42/";
const GETCHU_THUMB: &str = "https://www.getchu.com/brandnew/42/c42package_ss.jpg";
const GETCHU_GATE: &str = r#"<h1>年齢確認</h1><form><input name="getchu_adalt_flag"></form>"#;
const GETCHU_SEARCH_HTML: &str = r#"
<script>document.cookie = "getchu_adalt_flag=getchu.com";</script>
<UL CLASS="display">
  <!--作品ループ部分-->
  <LI><A HREF="../soft.phtml?id=42"><IMG SRC="/blank.gif"
    DATA-ORIGINAL="../brandnew/42/c42package_ss.jpg"></A>
    <A HREF="../soft.phtml?id=42" CLASS="blueb">千恋＊万花 初回限定版</A>
    <BR>発売日：2016/07/29<BR>ブランド名：<A HREF="/brand/3">ゆずソフト</A>
  </LI>
</UL>"#;
pub(super) const GETCHU_DETAIL_HTML: &str = r#"
<TABLE ID="soft_table" width="100%">
  <tr>
    <td rowspan="2"><a href="/brandnew/42/rc42package.jpg">裏面</a><IMG SRC="/brandnew/42/c42package.jpg"></td>
    <th colspan="2"><H2 ID="soft-title">千恋＊万花 初回限定版 <a href="/related">（このタイトルの関連商品）</a></H2></th>
  </tr>
  <tr>
    <th>
      <table>
        <TR><TD>ブランド：</TD><TD><a href="/brand/3">ゆずソフト</a><a href="/php/search.phtml?search_brand_id=3">（このブランドの作品一覧）</a></TD></TR>
        <tr><td>発売日：</td><td>2016/07/29</td></tr>
        <tr><td>ジャンル：</td><td>恋愛ADV</td></tr>
        <tr><td colspan="2"><table class="deadline"><tr><th>予約締切</th><td>2016/06/24</td></tr></table></td></tr>
        <tr><td>サブジャンル：</td><td><a>恋愛ADV</a>、<a>学園</a> <a href="/php/sub_genre.phtml">[一覧]</a></td></tr>
        <tr><td>カテゴリ：</td><td><a>和風</a><br><a>ファンタジー</a></td></tr>
        <tr><td>原画：</td><td>こぶいち、むりりん</td></tr>
        <tr><td>シナリオ：</td><td>天宮りつ、こぶいち</td></tr>
      </table>
    </th>
  </tr>
</TABLE>
<h3 class="tabletitle soft">作品紹介</h3>
<div class="tablebody"><div>舞台は　<b>温泉街</b>。</div><br> 出会い &amp; 物語。</div>
<h3 class="tabletitle">あらすじ</h3>
<div class="tablebody"><p>剣を抜いた少年。</p><script>hide()</script></div>
<h3 class="tabletitle">特典情報</h3><div class="tablebody">予約特典</div>
<img src="/brandnew/42/c42sample3_s.jpg">
<a href="https://www.getchu.com/brandnew/42/c42sample2.jpg"><img src="/brandnew/42/c42sample2_s.jpg"></a>
<img src="/brandnew/42/c42sample1.jpg"><a href="/brandnew/42/c42sample2.jpg">拡大</a>
"#;

fn getchu_html(options: HttpOptions, html: &str) -> HttpResponse {
    assert_eq!(
        options.headers,
        BTreeMap::from([
            ("Cookie".into(), "getchu_adalt_flag=getchu.com".into()),
            ("User-Agent".into(), "Mozilla/5.0".into()),
            ("Referer".into(), GETCHU_HOME.into())
        ])
    );
    let (body, _, malformed) = encoding_rs::EUC_JP.encode(html);
    assert!(!malformed);
    HttpResponse {
        status: 200,
        headers: reqwest::header::HeaderMap::from_iter([(
            reqwest::header::CONTENT_TYPE,
            "text/html; charset=EUC-JP".parse().unwrap(),
        )]),
        body: body.into_owned(),
    }
}

pub(super) fn getchu_mock(
    method: &str,
    url: &str,
    options: HttpOptions,
) -> Result<HttpResponse, &'static str> {
    assert_eq!(method, "GET");
    match url {
            "https://www.getchu.com/php/search.phtml?genre=pc_soft&search_keyword=%C0%E9%CE%F8&gc=gc&list_count=30" => {
                let extra: String = (43..55)
                    .map(|id| format!(r#"<LI><A HREF="../soft.phtml?id={id}" CLASS="blueb">作品 {id}</A>"#))
                    .collect();
                Ok(getchu_html(options, &GETCHU_SEARCH_HTML.replace("</UL>", &(extra + "</UL>"))))
            }
            "https://www.getchu.com/php/search.phtml?genre=doujin&search_keyword=%C0%E9%CE%F8&gc=gc&list_count=30" => {
                let html = GETCHU_SEARCH_HTML.replace("<LI>", "").replace("</LI>", "");
                Ok(getchu_html(options, &html))
            }
            "https://www.getchu.com/php/search.phtml?genre=all&search_keyword=Missing&gc=gc&list_count=30" => {
                Ok(getchu_html(options, r#"<ul class="display"></ul>"#))
            }
            "https://www.getchu.com/php/search.phtml?genre=pc_soft&gc=gc" => {
                Ok(getchu_html(options, GETCHU_SEARCH_HTML))
            }
            GETCHU_DETAIL => Ok(getchu_html(options, GETCHU_DETAIL_HTML)),
            "https://www.getchu.com/item/43/" => {
                let html = GETCHU_DETAIL_HTML.replace("2016/07/29", "2027年春 予定");
                Ok(getchu_html(options, &html))
            }
            "https://www.getchu.com/item/44/" => {
                Ok(getchu_html(options, r#"<h2 id="soft-title">千恋＊万花</h2>"#))
            }
            "https://www.getchu.com/brandnew/42/c42package.jpg"
            | "https://www.getchu.com/brandnew/42/rc42package.jpg"
            | "https://www.getchu.com/brandnew/42/c42sample2.jpg" => {
                assert_eq!(options.headers, BTreeMap::from([("Referer".into(), GETCHU_DETAIL.into())]));
                Ok(HttpResponse {
                    status: if url.ends_with("/c42package.jpg") { 404 } else { 200 },
                    headers: Default::default(),
                    body: [b"\xff\xd8\xff\xe0".as_slice(), url.as_bytes()].concat(),
                })
            }
            _ => panic!("unexpected Getchu fixture request {url}"),
        }
}

#[tokio::test]
async fn getchu_search_euc_jp_and_same_origin_thumbnails() {
    let dir = tempfile::tempdir().unwrap();
    let (manager, config, item_id) = context_matching_library(dir.path(), "Game", json!({})).await;
    *manager.mock.lock().unwrap() = Some(getchu_mock);
    let result = manager
        .search_game(&item_id, "getchu", &config, Some("千恋"))
        .await
        .unwrap();
    assert_eq!(result.candidates.len(), 10);
    let first = &result.candidates[0].candidate;
    assert_eq!(first.id, "42");
    assert_eq!(first.title, "千恋＊万花");
    assert_eq!(first.aliases, ["千恋＊万花 初回限定版", "千恋＊万花"]);
    assert_eq!(first.developers, ["ゆずソフト"]);
    assert_eq!(first.year.as_deref(), Some("2016"));
    assert_eq!(first.subtitle.as_deref(), Some("2016 · ゆずソフト"));
    assert!(first.thumb_headers.is_empty());
    let query = first
        .thumb_url
        .as_deref()
        .unwrap()
        .strip_prefix("/api/v1/admin/plugins/getchu/thumb?")
        .unwrap();
    assert_eq!(
        url::form_urlencoded::parse(query.as_bytes()).collect::<Vec<_>>(),
        [
            ("url".into(), GETCHU_THUMB.into()),
            ("referer".into(), GETCHU_HOME.into())
        ]
    );
    let registry = manager.registry();
    let (runtime, mut ctx) = manager
        .invocation(
            &registry,
            registry.plugin("getchu").unwrap(),
            &config,
            BTreeMap::new(),
            true,
        )
        .unwrap();
    for term in ["getchu:42", "gc:42", "GC-42", "getchu=42", "42"] {
        let direct = runtime.call_search(&ctx, term).await.unwrap();
        assert_eq!(direct.len(), 1);
        assert_eq!(direct[0].confidence, Some(1.0));
        assert_eq!(direct[0].id, "42");
        assert_eq!(direct[0].title, "千恋＊万花");
    }
    ctx.external_ids.insert("getchu".into(), "42".into());
    assert_eq!(
        runtime.call_search(&ctx, "Folder").await.unwrap()[0].confidence,
        Some(1.0)
    );
    ctx.external_ids.clear();
    ctx.settings.insert("genre".into(), json!("doujin"));
    ctx.settings
        .insert("strip_edition_suffix".into(), json!(false));
    let doujin = runtime.call_search(&ctx, "千恋").await.unwrap();
    assert_eq!(doujin.len(), 1);
    assert_eq!(doujin[0].title, "千恋＊万花 初回限定版");
    assert_eq!(doujin[0].aliases, ["千恋＊万花 初回限定版"]);
    ctx.settings.insert("genre".into(), json!("all"));
    assert!(runtime
        .call_search(&ctx, "Missing")
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn getchu_fetch_metadata_and_download_artwork_with_referer() {
    let dir = tempfile::tempdir().unwrap();
    let (manager, config, item_id) = context_matching_library(dir.path(), "Game", json!({})).await;
    *manager.mock.lock().unwrap() = Some(getchu_mock);
    let registry = manager.registry();
    let (runtime, mut ctx) = manager
        .invocation(
            &registry,
            registry.plugin("getchu").unwrap(),
            &config,
            BTreeMap::new(),
            true,
        )
        .unwrap();
    let request = all_artwork("42");
    let payload = runtime.call_fetch(&ctx, &request).await.unwrap();
    let meta = &payload.metadata;
    assert_eq!(meta.title.as_deref(), Some("千恋＊万花"));
    assert_eq!(
        meta.details.original_title.as_deref(),
        Some("千恋＊万花 初回限定版")
    );
    assert_eq!(meta.details.developers, ["ゆずソフト"]);
    assert_eq!(meta.details.release_date.as_deref(), Some("2016-07-29"));
    assert_eq!(
        meta.summary.as_deref(),
        Some("舞台は 温泉街。 出会い & 物語。\n\n剣を抜いた少年。")
    );
    assert_eq!(meta.tags, ["恋愛ADV", "学園", "和風", "ファンタジー"]);
    let cover = |file| json!({"url": format!("{GETCHU_HOME}brandnew/42/{file}"), "headers": {"Referer": GETCHU_DETAIL}});
    let samples = json!([cover("c42sample2.jpg"), cover("c42sample1.jpg")]);
    assert_eq!(
        serde_json::to_value(&payload.assets).unwrap(),
        json!({
            "cover_p": [cover("c42package.jpg"), cover("rc42package.jpg")],
            "hero": samples,
            "cover_wide": samples,
        })
    );
    ctx.settings
        .insert("include_staff_tags".into(), json!(true));
    ctx.settings
        .insert("strip_edition_suffix".into(), json!(false));
    let metadata_only = runtime
        .call_fetch(
            &ctx,
            &FetchRequest {
                id: "43".into(),
                want_artwork: false,
                slots: request.slots.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        metadata_only.metadata.title.as_deref(),
        Some("千恋＊万花 初回限定版")
    );
    assert_eq!(
        metadata_only.metadata.details.release_date.as_deref(),
        Some("2027年春 予定")
    );
    assert_eq!(
        metadata_only.metadata.tags,
        [
            "恋愛ADV",
            "学園",
            "和風",
            "ファンタジー",
            "こぶいち",
            "むりりん",
            "天宮りつ"
        ]
    );
    assert!(metadata_only.assets.is_empty());
    let applied = manager
        .apply_game(
            &item_id,
            "getchu",
            &config,
            &request,
            ScrapeMode::ReplaceAll,
        )
        .await
        .unwrap();
    assert!(applied.warnings.is_empty());
    assert_eq!(applied.game.external_ids["getchu"], "42");
    assert_eq!(applied.game.title, "千恋＊万花");
    assert_eq!(
        applied.updated_assets,
        [AssetSlot::CoverP, AssetSlot::CoverWide, AssetSlot::Hero]
    );
    for (slot, file) in [
        (AssetSlot::CoverP, "rc42package.jpg"),
        (AssetSlot::CoverWide, "c42sample2.jpg"),
        (AssetSlot::Hero, "c42sample2.jpg"),
    ] {
        let path = &applied.game.assets[&slot];
        assert!(path.starts_with(manager.data_dir.join("meta").join(&item_id)));
        let url = format!("{GETCHU_HOME}brandnew/42/{file}");
        assert_eq!(
            fs::read(path).unwrap(),
            [b"\xff\xd8\xff\xe0".as_slice(), url.as_bytes()].concat()
        );
    }
    assert!(runtime
        .call_fetch(&ctx, &all_artwork("gc:42"))
        .await
        .unwrap_err()
        .contains("必须为纯数字"));
    assert!(runtime
        .call_fetch(&ctx, &all_artwork("44"))
        .await
        .unwrap_err()
        .contains("缺少标题或规格表"));
}

#[tokio::test]
async fn getchu_connectivity_and_age_gate() {
    let dir = tempfile::tempdir().unwrap();
    let (manager, config, item_id) = context_matching_library(dir.path(), "Game", json!({})).await;
    *manager.mock.lock().unwrap() = Some(getchu_mock);
    assert!(manager.test_plugin("getchu", &config).await.unwrap().ok);
    *manager.mock.lock().unwrap() = Some(|method, url, options| {
        assert_eq!(method, "GET");
        assert!(matches!(
                url,
                GETCHU_DETAIL
                    | "https://www.getchu.com/php/search.phtml?genre=pc_soft&search_keyword=%C0%E9%CE%F8&gc=gc&list_count=30"
                    | "https://www.getchu.com/php/search.phtml?genre=pc_soft&gc=gc"
            ));
        Ok(getchu_html(options, GETCHU_GATE))
    });
    let Err(error) = manager
        .search_game(&item_id, "getchu", &config, Some("千恋"))
        .await
    else {
        panic!("search should reject the age gate");
    };
    assert!(error.contains("Getchu 年龄确认未通过"), "{error}");
    assert!(manager
        .apply_game(
            &item_id,
            "getchu",
            &config,
            &all_artwork("42"),
            ScrapeMode::ReplaceAll
        )
        .await
        .unwrap_err()
        .contains("Getchu 年龄确认未通过"));
    let probe = manager.test_plugin("getchu", &config).await.unwrap();
    assert!(!probe.ok);
    assert_eq!(probe.message, "Getchu 年龄确认未通过");
}
