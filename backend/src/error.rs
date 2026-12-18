//! Keep operator messages independent from workflow control. Changing a
//! translated string must not make a rate limit fan out into more requests.
use super::*;

#[derive(Debug, Clone, Copy)]
enum Recovery {
    Stop,
    Retry,
    Split,
    SplitOrRetry,
}

#[derive(Debug)]
pub(crate) struct Error {
    pub status: StatusCode,
    pub message: String,
    recovery: Recovery,
}
impl Error {
    pub fn new(status: StatusCode, msg: impl Into<String>) -> Self {
        Self {
            status,
            message: msg.into(),
            recovery: Recovery::Stop,
        }
    }
    pub fn context(mut self, stage: &str) -> Self {
        self.message = format!("{stage} · {}", self.message);
        self
    }
    pub fn bad(msg: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, msg)
    }
    pub fn denied() -> Self {
        Self::new(StatusCode::FORBIDDEN, "没有操作权限")
    }
    pub fn login() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "请重新登录，已保存的答案会保留")
    }
    pub fn missing() -> Self {
        Self::new(StatusCode::NOT_FOUND, "未找到记录或无权访问")
    }
    pub fn conflict(msg: &str) -> Self {
        Self::new(StatusCode::CONFLICT, msg)
    }
    pub fn unavailable(msg: &str) -> Self {
        Self {
            recovery: Recovery::Retry,
            ..Self::new(StatusCode::SERVICE_UNAVAILABLE, msg)
        }
    }
    pub fn batch(msg: &str) -> Self {
        Self::unavailable(msg).with_split()
    }
    pub fn with_split(mut self) -> Self {
        self.recovery = if self.can_retry() {
            Recovery::SplitOrRetry
        } else {
            Recovery::Split
        };
        self
    }
    pub fn can_split(&self) -> bool {
        matches!(self.recovery, Recovery::Split | Recovery::SplitOrRetry)
    }
    pub fn can_retry(&self) -> bool {
        matches!(self.recovery, Recovery::Retry | Recovery::SplitOrRetry)
    }
}
impl From<multi_llm_lib::Error> for Error {
    fn from(err: multi_llm_lib::Error) -> Self {
        let mut result = if err.can_retry() {
            Self::unavailable(&err.message)
        } else {
            Self::bad(&err.message)
        };
        if err.can_split() {
            result = result.with_split()
        }
        result
    }
}
impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        if matches!(e, sqlx::Error::RowNotFound) {
            return Self::missing();
        }
        if let Some(db) = e.as_database_error() {
            if db.is_unique_violation() {
                return Self::conflict("已存在相同记录，请刷新查看");
            }
            eprintln!("database operation failed, code={:?}", db.code());
        } else {
            eprintln!("database operation failed")
        }
        Self::unavailable("数据库暂时不可用，请稍后重试")
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.status, Json(json!({"error":self.message}))).into_response()
    }
}
pub(crate) fn check(ok: bool, msg: &str) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::bad(msg)) }
}

#[cfg(test)]
#[test]
fn retries_are_independent_of_operator_wording() {
    let limited = Error::unavailable("gateway limit 超时").context("试卷");
    let split = Error::batch("gateway limit 超时").context("答卷");
    assert!(limited.can_retry() && !limited.can_split());
    assert!(split.can_retry() && split.can_split());
    let length = Error::from(multi_llm_lib::complete("length").unwrap_err());
    assert!(length.can_split() && !length.can_retry());
    let refused = Error::bad("流式请求不支持");
    assert!(!refused.can_retry() && !refused.can_split());
}
