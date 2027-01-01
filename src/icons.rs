//! Local, decorative line art on a 24 × 24 grid. Longer phrases take
//! precedence over individual words, then the first group wins ties.
use crate::NodeShape;

struct Icon {
    terms: &'static str,
    path: &'static str,
}

const ICONS: &[Icon] = &[
    Icon {
        terms: "error|errors|exception|failure|failed|warning|alert|alarm|fault|timeout|dead letter queue|dlq|panic|invalid",
        path: "M12 3 22 21H2Z M12 10v4m0 3v.3",
    },
    Icon {
        terms: "done|success|succeeded|complete|completed|approved|accepted|ok|finish|verified",
        path: "M3 12l6 6L21 5",
    },
    Icon {
        terms: "postgres|postgresql|database|db|sql|mysql|mariadb|sqlite|mongodb|mongo|dynamodb|rds|aurora|cassandra|cockroachdb|oracle database|sql server|azure sql|cosmos db|cosmosdb|cloud sql|bigtable|spanner|firestore|firebase|neo4j|supabase|planetscale|d1|redshift|bigquery|snowflake|data warehouse|clickhouse|influxdb|timescaledb",
        path: "M3 6a9 3 0 1 0 18 0 9 3 0 1 0-18 0v12a9 3 0 0 0 18 0V6 M3 12a9 3 0 0 0 18 0",
    },
    Icon {
        terms: "cache|caching|redis|memcached|elasticache|memorystore|valkey|varnish|session store",
        path: "M2 7l10-5 10 5-10 5Z M2 12l10 5 10-5 M2 17l10 5 10-5",
    },
    Icon {
        terms: "queue|queues|sqs|sns|rabbitmq|kafka|pub sub|pubsub|service bus|event hub|event hubs|eventbridge|kinesis|nats|pulsar|activemq|broker|message bus|event bus|stream|streams|topic|msk|mq|enqueue|dequeue|cloud tasks",
        path: "M2 4h20v6H2Z M2 14h20v6H2Z M6 7h1m-1 10h1",
    },
    Icon {
        terms: "lambda|functions|function|serverless|azure functions|cloud functions|worker|workers|process|processing|compute|job|trigger|handler|batch",
        path: "M14 2 3 14h8l-1 8 11-12h-8Z",
    },
    Icon {
        terms: "client|clients|web client|browser|desktop|frontend|front end|ui|web app|website|dashboard|portal|laptop|spa|react|angular|vue|nextjs",
        path: "M2 3h20v14H2Z M12 17v4m-5 0h10",
    },
    Icon {
        terms: "mobile|mobile client|phone|ios|android|smartphone|mobile app",
        path: "M6 2h12v20H6Z M11 19h2",
    },
    Icon {
        terms: "user|users|customer|customers|admin|administrator|operator|actor|visitor",
        path: "M8 7a4 4 0 1 0 8 0 4 4 0 1 0-8 0 M4 21v-2a8 6 0 0 1 16 0v2Z",
    },
    Icon {
        terms: "api gateway|gateway|load balancer|alb|elb|nlb|router|proxy|reverse proxy|nginx|envoy|ingress|egress|apim|api management|traefik|application gateway|kong|istio",
        path: "M3 12h6Q12 12 12 9V8Q12 5 15 5H22l-3-3m3 3-3 3 M9 12q3 0 3 3v1q0 3 3 3h7l-3-3m3 3-3 3",
    },
    Icon {
        terms: "storage|s3|bucket|blob|blob storage|gcs|cloud storage|object storage|efs|ebs|disk|volume|nas|filesystem|file system|data lake|hdfs|r2|backup|archive",
        path: "M3 5a9 3 0 1 0 18 0 9 3 0 1 0-18 0l3 15q6 4 12 0l3-15",
    },
    Icon {
        terms: "docker|container|containers|kubernetes|k8s|aks|eks|gke|ecs|ecr|acr|pod|pods|cluster|fargate|cloud run|openshift|helm|registry|container apps",
        path: "M2 7l10-5 10 5v10l-10 5-10-5Z M2 7l10 5 10-5 M12 12v10",
    },
    Icon {
        terms: "server|servers|host|vm|vms|virtual machine|ec2|compute engine|gce|instance|backend|back end|service|microservice|microservices|app service|bare metal|vps|datacenter",
        path: "M5 2h14v20H5Z M8 6h8M8 10h8M8 18h1",
    },
    Icon {
        terms: "auth|authentication|authorization|oauth|oauth2|oidc|jwt|sso|login|identity|iam|cognito|okta|auth0|entra|active directory|vault|key vault|kms|secrets|secret|password|tls|ssl|encryption|token|keycloak|rbac|certificate",
        path: "M4 10h16v12H4Z M7 10V7a5 5 0 0 1 10 0v3 M12 15v3",
    },
    Icon {
        terms: "firewall|waf|security|shield|defender|policy|guardduty|vpn|antivirus",
        path: "M12 2 3 6v5q0 7 9 11 9-4 9-11V6Z M8 12l3 3 5-6",
    },
    Icon {
        terms: "api|rest|graphql|grpc|rpc|http|https|webhook|websocket|request|response|endpoint|sdk|tcp|udp|mqtt",
        path: "M2 7h20l-4-4m4 4-4 4 M22 17H2l4 4m-4-4 4-4",
    },
    Icon {
        terms: "payload|json|xml|yaml|csv|file|document|schema|config|configuration|data|metadata|report|pdf",
        path: "M5 2h9l5 5v15H5Z M14 2v6h5 M9 12h6m-6 5h6",
    },
    Icon {
        terms: "aws|amazon web services|azure|gcp|google cloud|cloud|ibm cloud|oci|digitalocean|linode|heroku|vercel|netlify|alibaba cloud|openstack",
        path: "M6 19a5 5 0 0 1 0-10 7 7 0 0 1 13 2 4 4 0 0 1 0 8Z",
    },
    Icon {
        terms: "internet|dns|route 53|route53|cdn|cloudfront|cloudflare|akamai|fastly|network|vpc|vnet|subnet|wan|lan|nat|edge|front door",
        path: "M2 12a10 10 0 1 0 20 0 10 10 0 1 0-20 0 M2 12h20 M12 2q-9 10 0 20 9-10 0-20",
    },
    Icon {
        terms: "observability|monitoring|monitor|metrics|logs|logging|tracing|telemetry|cloudwatch|datadog|prometheus|grafana|splunk|sentry|analytics|azure monitor|cloud monitoring|kibana|jaeger|new relic",
        path: "M2 12h5l3-9 4 18 3-9h5",
    },
    Icon {
        terms: "search|index|elasticsearch|opensearch|algolia|solr|lookup|query",
        path: "M3 10a7 7 0 1 0 14 0 7 7 0 1 0-14 0 M15 15l7 7",
    },
    Icon {
        terms: "mail|email|smtp|ses|sendgrid|notification|notifications|sms|sns notification|slack|message",
        path: "M2 5h20v14H2Z M2 5l10 8L22 5",
    },
    Icon {
        terms: "cron|timer|scheduler|schedule|cloud scheduler|delay|wait|retry|retries|clock",
        path: "M2 12a10 10 0 1 0 20 0 10 10 0 1 0-20 0 M12 6v6l4 3",
    },
    Icon {
        terms: "git|github|gitlab|bitbucket|repo|repository|ci|cd|ci cd|pipeline|build|deploy|deployment|jenkins|github actions|terraform|ansible|devops|argo|argocd",
        path: "M4 5a2 2 0 1 0 4 0 2 2 0 1 0-4 0 M6 7v10 M4 19a2 2 0 1 0 4 0 2 2 0 1 0-4 0 M6 15q12 0 12-8 M16 5a2 2 0 1 0 4 0 2 2 0 1 0-4 0",
    },
    Icon {
        terms: "ai|ml|llm|model|inference|gpu|cpu|openai|gemini|bedrock|vertex ai|sagemaker|machine learning|embeddings|agent|tpu",
        path: "M5 5h14v14H5Z M9 9h6v6H9Z M9 2v3m6-3v3M9 19v3m6-3v3M2 9h3m-3 6h3M19 9h3m-3 6h3",
    },
];

pub(crate) fn for_label(shape: NodeShape, lines: &[String], width: f32) -> Option<&'static str> {
    use std::{collections::HashMap, sync::LazyLock};
    if !matches!(shape, NodeShape::Rectangle | NodeShape::Stadium) {
        return None;
    }
    // Allow for wider browser fonts than the layout's average character width.
    // Reserve 30px for the icon and inset, plus 6px of space on each side of the text.
    if lines
        .iter()
        .any(|line| line.chars().count() as f32 * 8.25 + 42.0 > width)
    {
        return None;
    }
    static INDEX: LazyLock<HashMap<&str, usize>> = LazyLock::new(|| {
        let mut index = HashMap::new();
        for (i, icon) in ICONS.iter().enumerate() {
            for term in icon.terms.split('|') {
                index.insert(term, i);
            }
        }
        index
    });
    let label = lines.join(" ").to_ascii_lowercase();
    let words: Vec<_> = label
        .split(|c: char| !c.is_alphanumeric())
        .filter(|s| !s.is_empty())
        .collect();
    for size in (1..=3).rev() {
        if let Some(i) = words
            .windows(size)
            .filter_map(|phrase| INDEX.get(phrase.join(" ").as_str()))
            .min()
        {
            return Some(ICONS[*i].path);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lookup(label: &str) -> Option<&'static str> {
        for_label(NodeShape::Rectangle, &[label.to_owned()], 400.0)
    }

    #[test]
    fn every_alias_resolves_to_its_group() {
        for icon in ICONS {
            for term in icon.terms.split('|') {
                assert_eq!(lookup(term), Some(icon.path), "{term}");
            }
        }
    }

    #[test]
    fn matches_whole_words_and_prefers_specific_phrases() {
        assert_eq!(
            for_label(NodeShape::Rectangle, &["Postgres".into()], 90.0),
            None
        );
        assert_eq!(lookup("AWS/PostgreSQL"), lookup("db"));
        assert_eq!(lookup("Azure Functions"), lookup("lambda"));
        assert_eq!(lookup("API-Gateway"), lookup("router"));
        assert_eq!(lookup("Queue job"), lookup("sqs"));
        assert_eq!(lookup("Show error"), lookup("failure"));
        assert_eq!(lookup("buildings rediscover clientside"), None);
        assert_eq!(
            for_label(NodeShape::Diamond, &["Payload valid?".into()], 180.0),
            None
        );
    }
}
