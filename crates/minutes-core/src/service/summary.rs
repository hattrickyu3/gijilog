//! 要約を人が直す・元に戻す。要約を作るのは、つないだ AI（`service/ai_link.rs`）。

use super::MinutesService;
use crate::domain::summary::SummaryScope;
use crate::domain::view::AppError;

impl MinutesService {
    pub fn edit_summary(
        &self,
        session_id: &str,
        scope: SummaryScope,
        text: &str,
    ) -> Result<u64, AppError> {
        self.writer(session_id)?.edit_summary(scope, text)
    }

    pub fn revert_summary(&self, session_id: &str, scope: SummaryScope) -> Result<u64, AppError> {
        self.writer(session_id)?.revert_summary(scope)
    }
}
