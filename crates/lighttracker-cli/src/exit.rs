use std::process::ExitCode;

use lighttracker_cli_core::diagnostics::ExitClass;

#[must_use]
pub const fn exit_code_of(class: ExitClass) -> u8 {
    match class {
        ExitClass::Success => 0,
        ExitClass::Failed => 1,
        ExitClass::Usage => 2,
        ExitClass::TargetRefused => 3,
        ExitClass::VerdictFailed => 4,
        ExitClass::Environment => 69,
        ExitClass::Internal => 70,
        ExitClass::SignalInt => 130,
        ExitClass::ClosedPipe => 141,
        ExitClass::SignalTerm => 143,
    }
}

#[must_use]
pub(crate) fn process_exit_code(class: ExitClass) -> ExitCode {
    ExitCode::from(exit_code_of(class))
}

#[cfg(test)]
mod tests {
    use lighttracker_cli_core::diagnostics::ALL_EXIT_CLASSES;

    use super::*;

    #[test]
    fn exit_code_table_pins_every_class_and_excludes_unmapped_codes() {
        let pinned: Vec<(ExitClass, u8)> = ALL_EXIT_CLASSES
            .iter()
            .map(|&c| (c, exit_code_of(c)))
            .collect();
        assert_eq!(
            pinned,
            vec![
                (ExitClass::Success, 0),
                (ExitClass::Failed, 1),
                (ExitClass::Usage, 2),
                (ExitClass::TargetRefused, 3),
                (ExitClass::VerdictFailed, 4),
                (ExitClass::Environment, 69),
                (ExitClass::Internal, 70),
                (ExitClass::SignalInt, 130),
                (ExitClass::ClosedPipe, 141),
                (ExitClass::SignalTerm, 143),
            ]
        );
        for unmapped in [5_u8, 75, 78, 101] {
            assert!(
                ALL_EXIT_CLASSES
                    .iter()
                    .all(|&c| exit_code_of(c) != unmapped),
                "unmapped exit code {unmapped} must never be emitted"
            );
        }
    }

    #[test]
    fn batch_precedence_ranks_usage_above_internal_env_failed_verdict_target_success() {
        let chain = [
            ExitClass::Success,
            ExitClass::TargetRefused,
            ExitClass::VerdictFailed,
            ExitClass::Failed,
            ExitClass::Environment,
            ExitClass::Internal,
            ExitClass::Usage,
        ];
        for (i, &lo) in chain.iter().enumerate() {
            for &hi in chain.iter().skip(i + 1) {
                assert_eq!(lo.combine_batch(hi), hi);
                assert_eq!(hi.combine_batch(lo), hi);
            }
        }
        assert_eq!(
            ExitClass::Usage.combine_batch(ExitClass::SignalInt),
            ExitClass::SignalInt
        );
        assert_eq!(
            ExitClass::ClosedPipe.combine_batch(ExitClass::Usage),
            ExitClass::ClosedPipe
        );
    }
}
