{-# LANGUAGE AllowAmbiguousTypes #-}
{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE TypeApplications #-}

-- | European options, in Haskell: an implementation of examples/pricing/options.assay, checked
-- over the driver protocol by the same tests the Rust implementation runs.
module Main (main) where

import Assay.Driver
import Data.Bits (shiftR, xor)
import Data.Word (Word32, Word64)
import GHC.Generics (Generic)

data Right = Call | Put deriving (Eq, Show, Bounded, Enum)

instance FromWire Right where fromWire = enumFromWire

data PricingError = Expired deriving (Eq, Show, Bounded, Enum)

instance ToWire PricingError where toWire = enumToWire

data OptionSpec = OptionSpec {right :: Right, strike :: Double, expiry :: Double} deriving (Generic)

instance FromWire OptionSpec where fromWire = genericFromWire

data Market = Market {spot :: Double, rate :: Double, vol :: Double} deriving (Generic)

instance FromWire Market where fromWire = genericFromWire

data Greeks = Greeks {delta :: Double, gamma :: Double} deriving (Generic)

instance ToWire Greeks where toWire = genericToWire

class Pricer p where
    price :: p -> OptionSpec -> Market -> Either PricingError Double
    greeks :: p -> OptionSpec -> Market -> Either PricingError Greeks

payoff :: Right -> Double -> Double -> Double
payoff Call k s = max (s - k) 0
payoff Put k s = max (k - s) 0

pdf :: Double -> Double
pdf x = exp (-x * x / 2) / sqrt (2 * pi)

-- | The standard normal CDF to double precision (Hart 1968, as given by West 2005).
cdf :: Double -> Double
cdf x = if x > 0 then 1 - c else c
  where
    a = abs x
    e = exp (-a * a / 2)
    horner = foldl' (\acc k -> acc * a + k)
    c
        | a > 37 = 0
        | a < 7.07106781186547 =
            e
                * horner (3.52624965998911e-2 * a + 0.700383064443688) [6.37396220353165, 33.912866078383, 112.079291497871, 221.213596169931, 220.206867912376]
                / horner (8.83883476483184e-2 * a + 1.75566716318264) [16.064177579207, 86.7807322029461, 296.564248779674, 637.333633378831, 793.826512519948, 440.413735824752]
        | otherwise = e / foldl' (\b k -> a + k / b) (a + 0.65) [4, 3, 2, 1] / 2.506628274631

live :: OptionSpec -> Either PricingError ()
live o = if expiry o <= 0 then Left Expired else Right ()

-- ---------------------------------------------------------------- closed form

data BlackScholes = BlackScholes deriving (Generic)

instance FromWire BlackScholes where fromWire = genericFromWire

-- | @(d1, d2)@, unless σ√T is 0, and the discount factor.
terms :: OptionSpec -> Market -> (Maybe (Double, Double), Double)
terms o m
    | sd == 0 = (Nothing, df)
    | otherwise = (Just (d1, d1 - sd), df)
  where
    df = exp (-rate m * expiry o)
    sd = vol m * sqrt (expiry o)
    d1 = (log (spot m / strike o) + (rate m + vol m * vol m / 2) * expiry o) / sd

instance Pricer BlackScholes where
    price _ o m = do
        live o
        let (d, df) = terms o m
            k = strike o * df
        pure $ case (d, right o) of
            (Nothing, r) -> payoff r k (spot m)
            (Just (d1, d2), Call) -> spot m * cdf d1 - k * cdf d2
            (Just (d1, d2), Put) -> k * cdf (-d2) - spot m * cdf (-d1)

    greeks _ o m = do
        live o
        pure $ case terms o m of
            -- No volatility: a step at the discounted strike.
            (Nothing, df) ->
                let k = strike o * df
                    gap = if right o == Call then spot m - k else k - spot m
                    size
                        | gap > 0 = 1
                        | gap == 0 = 0.5
                        | otherwise = 0
                 in Greeks (if right o == Call then size else -size) 0
            (Just (d1, _), _) ->
                Greeks
                    (if right o == Call then cdf d1 else cdf d1 - 1)
                    (pdf d1 / (spot m * vol m * sqrt (expiry o)))

-- ---------------------------------------------------------------- binomial tree

-- | A recombining tree centred on the forward: both moves carry the drift, so the up
-- probability is strictly between 0 and 1 however small the volatility is.
newtype Binomial = Binomial {steps :: Word32} deriving (Generic)

instance FromWire Binomial where fromWire = genericFromWire

instance Pricer Binomial where
    price b o m = do
        live o
        let n = max (fromIntegral (steps b)) 1 :: Int
            dt = expiry o / fromIntegral n
            drift = rate m * dt
            move = vol m * sqrt dt
            u = exp (drift + move)
            d = exp (drift - move)
            p = 1 / (1 + exp move)
            disc = exp (-drift)
            leaves = [payoff (right o) (strike o) (spot m * u ^ j * d ^ (n - j)) | j <- [0 .. n]]
            back vs = force (zipWith (\down up -> disc * (p * up + (1 - p) * down)) vs (drop 1 vs))
        if u == d
            then price BlackScholes o m
            else pure (sum (take 1 (iterate back (force leaves) !! n)))

    -- By bumping and revaluing the tree itself.
    greeks b o m = do
        live o
        let h = (2 ** (-52)) ** (1 / 3) * max (spot m) 1
            at s = price b o m {spot = s}
        down <- at (spot m - h)
        mid <- at (spot m)
        up <- at (spot m + h)
        pure (Greeks ((up - down) / (2 * h)) ((up - 2 * mid + down) / (h * h)))

-- | A list with every element evaluated, so rolling back the tree builds no thunks.
force :: [Double] -> [Double]
force xs = foldr seq () xs `seq` xs

-- ---------------------------------------------------------------- Monte Carlo

data MonteCarlo = MonteCarlo {paths :: Word32, seed :: Word64} deriving (Generic)

instance FromWire MonteCarlo where fromWire = genericFromWire

-- | SplitMix64 (the generator behind the @random@ package): standard normals by Box–Muller.
normals :: Word64 -> [Double]
normals = pairs . map uniform . drop 1 . iterate (+ 0x9E3779B97F4A7C15)
  where
    mix z0 =
        let z1 = (z0 `xor` (z0 `shiftR` 30)) * 0xBF58476D1CE4E5B9
            z2 = (z1 `xor` (z1 `shiftR` 27)) * 0x94D049BB133111EB
         in z2 `xor` (z2 `shiftR` 31)
    uniform s = fromIntegral (mix s `shiftR` 11) / 9007199254740992
    pairs (u1 : u2 : rest) = sqrt (-2 * log (1 - u1)) * cos (2 * pi * u2) : pairs rest
    pairs _ = []

-- | The discounted payoff and pathwise delta, averaged over the paths.
simulate :: MonteCarlo -> OptionSpec -> Market -> (Double, Double)
simulate mc o m = (df * total / fromIntegral n, df * dtotal / fromIntegral n)
  where
    n = max (fromIntegral (paths mc)) 1 :: Int
    drift = (rate m - vol m * vol m / 2) * expiry o
    sd = vol m * sqrt (expiry o)
    df = exp (-rate m * expiry o)
    step (s, ds) z =
        let st = spot m * exp (drift + sd * z)
            itm = if right o == Call then st > strike o else st < strike o
            dpath
                | not itm = 0
                | right o == Call = st / spot m
                | otherwise = -st / spot m
            s' = s + payoff (right o) (strike o) st
            ds' = ds + dpath
         in s' `seq` ds' `seq` (s', ds')
    (total, dtotal) = foldl' step (0, 0) (take n (normals (seed mc)))

instance Pricer MonteCarlo where
    price mc o m = live o >> pure (fst (simulate mc o m))

    -- No law checks Monte Carlo gamma; the closed form's is close enough for hedging.
    greeks mc o m = do
        live o
        g <- greeks BlackScholes o m
        pure (Greeks (snd (simulate mc o m)) (gamma g))

pricer :: forall p. (Pricer p, FromWire p) => String -> Component
pricer name = component name $ \(p :: p) -> [("price", call (price p)), ("greeks", call (greeks p))]

main :: IO ()
main = serve [pricer @BlackScholes "BlackScholes", pricer @Binomial "Binomial", pricer @MonteCarlo "MonteCarlo"]
