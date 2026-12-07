use laravel::config::Env;
use laravel::db::{self, col, values};
use laravel::testing::prelude::*;
use laravel::time::{Timestamp, ToSpan};
use laravel_rust_quebec::{Field, ModelSpec, QuebecServiceProvider, Strategy};
use laravel_rust_quebec_retention::{QuebecRetentionServiceProvider, reapply, run};

fn app() -> Application {
    Application::configure()
        .replace_env(Env::from_iter([
            ("APP_ENV", "testing"),
            (
                "APP_KEY",
                "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
            ),
            ("SESSION_DRIVER", "memory"),
            ("DB_CONNECTION", "primary"),
            ("DATABASE_URL", "sqlite::memory:"),
        ]))
        .with_providers(|providers| {
            providers.add(
                QuebecServiceProvider::new().model(
                    ModelSpec::new("Customer", "customers")
                        .field(
                            Field::new("name")
                                .anonymize(Strategy::Mask)
                                .retention(1.year()),
                        )
                        .field(
                            Field::new("tax_id")
                                .anonymize(Strategy::Keep)
                                .retention(5.years()),
                        ),
                ),
            );
            providers.add(QuebecRetentionServiceProvider);
        })
        .refresh_database()
        .create()
}

#[tokio::test]
async fn anonymizes_expired_columns_once_and_reapplies_after_a_restore() {
    app()
        .scope(async || {
            db::default_connection()?
                .schema()
                .create("customers", |table| {
                    table.id();
                    table.string("name").nullable();
                    table.string("tax_id").nullable();
                    table.timestamp("created_at");
                })
                .await?;
            let two_years_ago = Timestamp::now()
                .to_zoned_datetime(laravel::time::tz::TimeZone::UTC)
                .checked_sub(2.years())?
                .timestamp();
            db::table("customers")
                .insert(values! { name: "Ana", tax_id: "123", created_at: two_years_ago })
                .await?;

            let dry = run(true).await?;
            assert_eq!(
                dry.iter().map(|row| row.records).sum::<u64>(),
                1,
                "only name expired"
            );
            let name = || async {
                db::table("customers")
                    .filter(col("id").eq(1_i64))
                    .value::<String>("name")
                    .await
            };
            assert_eq!(
                name().await?.as_deref(),
                Some("Ana"),
                "dry run changes nothing"
            );

            run(false).await?;
            assert_eq!(name().await?.as_deref(), Some("A**"));
            run(false).await?;
            assert_eq!(
                name().await?.as_deref(),
                Some("A**"),
                "never anonymized twice"
            );

            db::table("customers")
                .filter(col("id").eq(1_i64))
                .update(values! { name: "Ana" })
                .await?;
            assert_eq!(reapply().await?, 1, "the restored value is erased again");
            assert_eq!(name().await?.as_deref(), Some("A**"));
            Ok::<(), laravel::Error>(())
        })
        .await
        .unwrap();
}
