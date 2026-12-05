//! Contract interfaces. Signatures from PopDEX's Order, UserConfig, Account and MegaPop
//! precompile docs, plus `batchPlaceOrders` / `batchCancelOrders` and their events from
//! the web app's shipped ABI (not in the public docs).

// The sol! macro generates constructors for events with many fields.
#![allow(clippy::too_many_arguments)]

use alloy_sol_types::sol;

sol! {
    #[derive(Debug, PartialEq)]
    struct BatchPlaceOrderItem {
        bytes32 clientOrderId;
        bytes32 orderParams;
        uint256 price;
        uint256 qty;
        uint256 slippage;
        address builder;
        uint256 builderFeeRate;
    }

    #[derive(Debug, PartialEq)]
    struct OptionalCategory { bool isSome; uint8 value; }
    #[derive(Debug, PartialEq)]
    struct OptionalOrderCategory { bool isSome; uint8 value; }
    #[derive(Debug, PartialEq)]
    struct OptionalBool { bool isSome; bool value; }

    #[derive(Debug, PartialEq)]
    struct UpdateLeverageRequest { uint8 newLeverage; uint16 symbolId; address tokenAddress; uint8 category; }

    /// Order precompile (0x...1000).
    interface IOrder {
        function placeOrder(address account, bytes32 clientOrderId, uint16 symbolId, bytes32 orderParams, uint256 price, uint256 qty, uint256 slippage, address builder, uint256 builderFeeRate) external returns (bool success);
        function batchPlaceOrders(address account, uint8 category, uint16 symbolId, BatchPlaceOrderItem[] items) external returns (bool success);
        function cancelOrder(address account, uint128 orderId, bytes32 clientOrderId) external returns (bool success);
        function batchCancelOrders(address account, uint16 symbolId, uint128[] orderIds, bytes32[] clientOrderIds) external returns (bool success);
        function cancelAllOrders(address account, uint16 symbolId, OptionalCategory category, OptionalOrderCategory orderCategory, OptionalBool isFullPositionTpsl) external returns (bool success);
        function closeAllPositions(address account, uint8 category, uint16 symbolId, uint8 positionSide) external returns (bool success);

        event OrderCreate(address indexed account, uint16 indexed symbol, uint128 orderId, bytes32 clientOid, int256 price, int256 qty, int256 borrowAmount, uint8 status, bool succeeded, uint32 code);
        event OrderCancel(address indexed account, uint128 orderId, bytes32 clientOid, bool succeeded, uint32 code);
        event OrderAllCancel(address indexed account, uint16 symbolId, OptionalCategory category, OptionalOrderCategory orderCategory, OptionalBool isFullPositionTpsl, bool succeeded, uint32 code);
        event OrderBatchCreate(address indexed account, uint16 indexed symbol, uint128[] orderIds, bytes32[] clientOids, uint8 succeededCount, uint8 failedCount, bool succeeded, uint32 code);
        event OrderBatchCancel(address indexed account, uint16 indexed symbol, uint128[] orderIds, bytes32[] clientOids, bool succeeded, uint32 code);
        event CloseAllPositions(address indexed account, uint128[] orderIds, uint16[] symbolIds, uint8[] positionSides, bool succeeded, uint32 code);
    }

    /// UserConfig precompile (0x...1009).
    interface IUserConfig {
        /// A mined `updateLeverage` can still be refused (PopDEX does not lower leverage under
        /// an open position): `succeeded` and `code` say.
        event LeverageUpdated(address indexed account, uint8 category, uint16 symbolId, address tokenAddress, uint8 newLeverage, bool succeeded, uint32 code);
        function updateLeverage(address account, UpdateLeverageRequest request) external returns (bool success);
        function updatePositionMode(address account, uint8 positionMode) external returns (bool success);
    }

    /// Account precompile (0x...1008). Signed by the user's main wallet (EIP-712), never by an agent.
    interface IAccount {
        function approveAgent(address agent, address delegator, bytes32 name, uint64 expiresAt, uint64 initialNonce, bool isGlobal) external;
        function revokeAgent(address agent) external;
        function replaceAgent(address oldAgent, address newAgent, uint64 expiresAt, uint64 initialNonce) external;
        function updateAgentExpiration(address agent, uint64 newExpiresAt) external;
    }

    /// Builder precompile (0x...1012). Signed by the user's main wallet (EIP-712), never by an agent.
    interface IBuilder {
        function authorizeBuilder(address builder, uint256 spotMaxFeeRate, uint256 futuresMaxFeeRate) external;
        function revokeBuilder(address builder) external;
    }

    #[derive(Debug, PartialEq)]
    struct MegaPopGlobalConfig { address settlementTokenAddress; uint256 poolInjectionRate; uint256 ticketThreshold; uint32 ticketCap; uint256 fixedPrizeCapPct; uint64 nextEpochStartAtMs; uint64 epochDurationMs; }
    #[derive(Debug, PartialEq)]
    struct PrizeTierConfig { uint8 tier; uint8 matchCount; uint8 payoutType; uint256 payoutValue; uint256 prizeBoostPctWhenMegaMiss; }
    #[derive(Debug, PartialEq)]
    struct MegaPopEpochPrizeTierResult { uint8 tier; uint8 matchCount; uint8 payoutType; uint256 payoutValue; uint256 prizeBoostPctWhenMegaMiss; uint256 winningAmountPerTicket; uint256 winningAmount; uint64 winningTicketCount; uint64 winningUserCount; }
    #[derive(Debug, PartialEq)]
    struct MegaPopEpochInfo { uint16 epoch; uint8 status; MegaPopGlobalConfig config; uint64 startAtMs; uint64 endAtMs; uint64 drawAtMs; uint32 winningNumber; bytes32 drawTxHash; uint64 winningTicketCount; uint64 winningUserCount; PrizeTierConfig[] tiersConfig; MegaPopEpochPrizeTierResult[] tiersResult; }
    #[derive(Debug, PartialEq)]
    struct PoolTokenAmountView { address tokenAddress; uint256 totalAmount; uint256 cumulativeInjectAmount; uint256 rolloverFromPrevAmount; uint256 rolloverToNextAmount; uint256 totalPayoutAmount; }

    /// Referral precompile (0x...1011). `bind` is signed by the user's main wallet (EIP-712).
    interface IReferral {
        function bind(bytes8 code) external;
        function getBoundCode(address user) external view returns (bytes8 code);
        event CodeBound(address indexed user, bytes8 referralCode, bool succeeded, uint32 code);
    }

    /// MegaPop precompile (0x...1013), read-only use.
    interface IMegaPop {
        function getLatestEpochId() external view returns (uint16 epochId);
        function getMegaPopEpochInfo(uint16 epoch) external view returns (MegaPopEpochInfo info);
        function getEpochPool(uint16 epoch) external view returns (PoolTokenAmountView[] pools);
        function getAccountTicketCount(uint16 epoch, address account) external view returns (uint64 ticketCount);
    }
}
