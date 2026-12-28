{-# LANGUAGE FlexibleContexts #-}
{-# LANGUAGE FlexibleInstances #-}
{-# LANGUAGE ScopedTypeVariables #-}
{-# LANGUAGE TypeOperators #-}
{-# LANGUAGE UndecidableInstances #-}

-- | The Haskell side of Assay's driver protocol (spec/bindings/driver.md). @base@ only.
--
-- A subject is ordinary Haskell: a record type per record, a sum of nullary constructors per
-- enum, a record per component holding its parameters, and a function per operation, usually
-- a type-class method taking the component first. A fallible operation returns
-- @Either e a@; its @Left@ is the spec's @Err@.
--
-- Values cross by two classes, 'FromWire' and 'ToWire'. Records get them from "GHC.Generics"
-- ('genericFromWire', 'genericToWire': fields by name), enums from @Show@, @Bounded@ and
-- @Enum@ ('enumFromWire', 'enumToWire': constructors by name):
--
-- > data OptionSpec = OptionSpec { right :: Right, strike :: Double, expiry :: Double }
-- >     deriving (Generic)
-- > instance FromWire OptionSpec where fromWire = genericFromWire
-- >
-- > main = serve [component "Binomial" $ \(p :: Binomial) ->
-- >     [("price", call (price p)), ("greeks", call (greeks p))]]
--
-- An operation's arguments come in the spec's order. Anything the subject throws, @error@
-- included, is a @panic@ reply, which fails the check with the message.
module Assay.Driver
    ( Json (..)
    , FromWire (..)
    , ToWire (..)
    , Callable (..)
    , Component
    , genericFromWire
    , genericToWire
    , enumFromWire
    , enumToWire
    , component
    , function
    , handle
    , parseJson
    , renderJson
    , serve
    ) where

import Control.Exception (SomeException, displayException, evaluate, try)
import Data.Char (chr, isHexDigit, isSpace, ord)
import Data.Int (Int32, Int64)
import Data.List (find)
import qualified Data.Map.Strict as Map
import Data.Word (Word32, Word64, Word8)
import GHC.Generics
import Numeric (readHex, showHex)
import System.IO

-- ---------------------------------------------------------------- JSON

-- | A JSON value. A number keeps its text, so a 64-bit integer arrives exactly. An object
-- keeps its fields in order.
data Json = Null | Bool Bool | Number String | Str String | Array [Json] | Object [(String, Json)]
    deriving (Eq, Show)

-- | Parses one JSON text.
parseJson :: String -> Either String Json
parseJson s = case value (skip s) of
    Right (v, rest) | all isSpace rest -> Right v
    Right _ -> Left "invalid JSON: trailing characters"
    Left e -> Left ("invalid JSON: " ++ e)
  where
    skip = dropWhile isSpace
    value ('{' : r) = object (skip r) []
    value ('[' : r) = array (skip r) []
    value ('"' : r) = fmap (\(t, r') -> (Str t, r')) (string r "")
    value ('t' : 'r' : 'u' : 'e' : r) = Right (Bool True, r)
    value ('f' : 'a' : 'l' : 's' : 'e' : r) = Right (Bool False, r)
    value ('n' : 'u' : 'l' : 'l' : r) = Right (Null, r)
    value r = case span (`elem` "+-0123456789.eE") r of
        ("", _) -> Left "unexpected character"
        (n, r') -> Right (Number n, r')
    object ('}' : r) acc = Right (Object (reverse acc), r)
    object ('"' : r) acc = do
        (k, r1) <- string r ""
        case skip r1 of
            ':' : r2 -> do
                (v, r3) <- value (skip r2)
                case skip r3 of
                    ',' : r4 -> object (skip r4) ((k, v) : acc)
                    '}' : r4 -> Right (Object (reverse ((k, v) : acc)), r4)
                    _ -> Left "expected ',' or '}'"
            _ -> Left "expected ':'"
    object _ _ = Left "expected a field name"
    array (']' : r) acc = Right (Array (reverse acc), r)
    array r acc = do
        (v, r1) <- value (skip r)
        case skip r1 of
            ',' : r2 -> array (skip r2) (v : acc)
            ']' : r2 -> Right (Array (reverse (v : acc)), r2)
            _ -> Left "expected ',' or ']'"
    string ('"' : r) acc = Right (reverse acc, r)
    string ('\\' : 'u' : a : b : c : d : r) acc
        | all isHexDigit [a, b, c, d] =
            let hi = hex [a, b, c, d]
             in case r of
                    '\\' : 'u' : e : f : g : h : r'
                        | hi >= 0xD800 && hi < 0xDC00 && all isHexDigit [e, f, g, h] ->
                            string r' (chr (0x10000 + (hi - 0xD800) * 0x400 + (hex [e, f, g, h] - 0xDC00)) : acc)
                    _ -> string r (chr hi : acc)
    string ('\\' : e : r) acc = string r (unescape e : acc)
    string (c : r) acc = string r (c : acc)
    string [] _ = Left "unterminated string"
    hex h = case readHex h of
        [(n, "")] -> n
        _ -> 0
    unescape 'n' = '\n'
    unescape 't' = '\t'
    unescape 'r' = '\r'
    unescape 'b' = '\b'
    unescape 'f' = '\f'
    unescape c = c

-- | One JSON text.
renderJson :: Json -> String
renderJson v = go v ""
  where
    go Null = showString "null"
    go (Bool b) = showString (if b then "true" else "false")
    go (Number n) = showString n
    go (Str s) = quote s
    go (Array xs) = showChar '[' . commas (map go xs) . showChar ']'
    go (Object fs) = showChar '{' . commas [quote k . showChar ':' . go x | (k, x) <- fs] . showChar '}'
    commas [] = id
    commas (x : xs) = x . foldr (\y acc -> showChar ',' . y . acc) id xs
    quote s = showChar '"' . foldr (\c acc -> escape c . acc) id s . showChar '"'
    escape '"' = showString "\\\""
    escape '\\' = showString "\\\\"
    escape '\n' = showString "\\n"
    escape c
        | ord c < 0x20 = showString "\\u" . showString (pad (showHex (ord c) ""))
        | otherwise = showChar c
    pad h = replicate (4 - length h) '0' ++ h

-- ---------------------------------------------------------------- values

-- | Decodes a JSON value.
class FromWire a where
    fromWire :: Json -> Either String a

-- | Encodes a value as JSON.
class ToWire a where
    toWire :: a -> Json

number :: (Read a) => String -> Json -> Either String a
number what (Number n) = case reads n of
    [(x, "")] -> Right x
    _ -> Left ("not a " ++ what ++ ": " ++ n)
number what v = Left ("expected a " ++ what ++ ", got " ++ renderJson v)

instance FromWire Double where
    fromWire (Number n) = case reads (fixExponent n) of
        [(x, "")] -> Right x
        _ -> Left ("not a number: " ++ n)
      where
        -- Haskell's reads takes "1e5" and "1.5e-3" but not "1.e5" or "1E5"; JSON allows the
        -- second.
        fixExponent = map (\c -> if c == 'E' then 'e' else c)
    fromWire v = Left ("expected a number, got " ++ renderJson v)

instance FromWire Int where fromWire = number "integer"
instance FromWire Int32 where fromWire = number "integer"
instance FromWire Int64 where fromWire = number "integer"
instance FromWire Integer where fromWire = number "integer"
instance FromWire Word8 where fromWire = number "integer"
instance FromWire Word32 where fromWire = number "integer"
instance FromWire Word64 where fromWire = number "integer"

instance FromWire Bool where
    fromWire (Bool b) = Right b
    fromWire v = Left ("expected a bool, got " ++ renderJson v)

instance {-# OVERLAPPING #-} FromWire String where
    fromWire (Str s) = Right s
    fromWire v = Left ("expected a string, got " ++ renderJson v)

instance (FromWire a) => FromWire [a] where
    fromWire (Array xs) = mapM fromWire xs
    fromWire v = Left ("expected an array, got " ++ renderJson v)

instance (FromWire a) => FromWire (Maybe a) where
    fromWire Null = Right Nothing
    fromWire v = Just <$> fromWire v

instance (FromWire a, FromWire b) => FromWire (a, b) where
    fromWire (Array [a, b]) = (,) <$> fromWire a <*> fromWire b
    fromWire v = Left ("expected a pair, got " ++ renderJson v)

instance (FromWire v) => FromWire (Map.Map String v) where
    fromWire (Object fs) = Map.fromList <$> mapM (\(k, x) -> (,) k <$> fromWire x) fs
    fromWire v = Left ("expected an object, got " ++ renderJson v)

instance ToWire Double where
    toWire x
        | isNaN x || isInfinite x = error ("returned " ++ show x ++ ", which JSON can't carry")
        | otherwise = Number (show x)

instance ToWire Int where toWire = Number . show
instance ToWire Int32 where toWire = Number . show
instance ToWire Int64 where toWire = Number . show
instance ToWire Integer where toWire = Number . show
instance ToWire Word8 where toWire = Number . show
instance ToWire Word32 where toWire = Number . show
instance ToWire Word64 where toWire = Number . show
instance ToWire Bool where toWire = Bool
instance {-# OVERLAPPING #-} ToWire String where toWire = Str
instance (ToWire a) => ToWire [a] where toWire = Array . map toWire
instance (ToWire a) => ToWire (Maybe a) where toWire = maybe Null toWire
instance (ToWire a, ToWire b) => ToWire (a, b) where toWire (a, b) = Array [toWire a, toWire b]
instance (ToWire v) => ToWire (Map.Map String v) where
    toWire m = Object [(k, toWire x) | (k, x) <- Map.toList m]
instance ToWire () where toWire () = Null

-- | An enum's constructor, by its name.
enumFromWire :: forall a. (Show a, Bounded a, Enum a) => Json -> Either String a
enumFromWire (Str s) = maybe (Left ("no variant `" ++ s ++ "`")) Right (find ((== s) . show) [minBound .. maxBound :: a])
enumFromWire v = Left ("a variant with values has no enum mapping: " ++ renderJson v)

enumToWire :: (Show a) => a -> Json
enumToWire = Str . show

-- | A record's fields, by name.
genericFromWire :: (Generic a, GFrom (Rep a)) => Json -> Either String a
genericFromWire (Object fs) = to <$> gfrom fs
genericFromWire v = Left ("expected an object, got " ++ renderJson v)

genericToWire :: (Generic a, GTo (Rep a)) => a -> Json
genericToWire = Object . gto . from

class GFrom f where
    gfrom :: [(String, Json)] -> Either String (f p)

instance (GFrom f) => GFrom (D1 c f) where gfrom fs = M1 <$> gfrom fs
instance (GFrom f) => GFrom (C1 c f) where gfrom fs = M1 <$> gfrom fs
instance GFrom U1 where gfrom _ = Right U1
instance (GFrom f, GFrom g) => GFrom (f :*: g) where gfrom fs = (:*:) <$> gfrom fs <*> gfrom fs
instance (Selector s, FromWire a) => GFrom (S1 s (K1 i a)) where
    gfrom fs =
        let name = selName (undefined :: S1 s (K1 i a) p)
         in case lookup name fs of
                Just v -> either (\e -> Left (name ++ ": " ++ e)) (Right . M1 . K1) (fromWire v)
                Nothing -> either (const (Left ("no field `" ++ name ++ "`"))) (Right . M1 . K1) (fromWire Null)

class GTo f where
    gto :: f p -> [(String, Json)]

instance (GTo f) => GTo (D1 c f) where gto (M1 x) = gto x
instance (GTo f) => GTo (C1 c f) where gto (M1 x) = gto x
instance GTo U1 where gto _ = []
instance (GTo f, GTo g) => GTo (f :*: g) where gto (a :*: b) = gto a ++ gto b
instance (Selector s, ToWire a) => GTo (S1 s (K1 i a)) where
    gto m@(M1 (K1 x)) = [(selName m, toWire x)]

-- ---------------------------------------------------------------- operations

-- | Something the driver can call with the request's arguments, in order: a function of
-- 'FromWire' arguments returning a 'ToWire' value, or @Either e a@ for a fallible operation.
class Callable f where
    call :: f -> [Json] -> Either String (Either Json Json)

instance {-# OVERLAPPING #-} (FromWire a, Callable r) => Callable (a -> r) where
    call f (x : xs) = fromWire x >>= \a -> call (f a) xs
    call _ [] = Left "too few arguments"

instance {-# OVERLAPPING #-} (ToWire e, ToWire a) => Callable (Either e a) where
    call r [] = Right (either (Left . toWire) (Right . toWire) r)
    call _ _ = Left "too many arguments"

instance {-# OVERLAPPABLE #-} (ToWire a) => Callable a where
    call r [] = Right (Right (toWire r))
    call _ _ = Left "too many arguments"

-- | A component, or a sketch function, by name.
data Component = Component String (Json -> String -> Maybe ([Json] -> Either String (Either Json Json)))

-- | A component built from its parameters (a record), and its operations by name.
component :: (FromWire c) => String -> (c -> [(String, [Json] -> Either String (Either Json Json))]) -> Component
component name ops = Component name $ \params op -> Just $ \args -> case fromWire params of
    Left e -> Left ("params of " ++ name ++ ": " ++ e)
    Right c -> maybe (Left (name ++ " has no operation `" ++ op ++ "`")) ($ args) (lookup op (ops c))

-- | A sketch's function.
function :: (Callable f) => String -> f -> Component
function name f = Component "" $ \_ op -> if op == name then Just (call f) else Nothing

field :: String -> Json -> Maybe Json
field k (Object fs) = lookup k fs
field _ _ = Nothing

-- | One request's reply. Exceptions escape; 'serve' turns them into panics.
handle :: [Component] -> Json -> Json
handle subjects request
    | Just _ <- field "protocol" request = Object [("protocol", Number "1")]
    | otherwise = case (field "component" request, field "op" request) of
        (Just (Str name), Just (Str op)) ->
            let params = maybe (Object []) id (field "params" request)
                args = case field "args" request of
                    Just (Object fs) -> map snd fs
                    _ -> []
                found = [f | Component n get <- subjects, n == name, Just f <- [get params op]]
             in case found of
                    [] -> panic (if null name then "the subject has no function `" ++ op ++ "`" else "the subject has no component `" ++ name ++ "`")
                    f : _ -> case f args of
                        Left e -> panic e
                        Right (Left e) -> Object [("err", e)]
                        Right (Right v) -> Object [("ok", v)]
        _ -> panic "a request names no component and op"
  where
    panic m = Object [("panic", Str m)]

-- | Answers requests, one JSON line each, until stdin closes.
serve :: [Component] -> IO ()
serve subjects = do
    hSetBuffering stdout LineBuffering
    hSetEncoding stdin utf8
    hSetEncoding stdout utf8
    loop
  where
    loop = do
        eof <- isEOF
        if eof
            then pure ()
            else do
                line <- getLine
                if all isSpace line
                    then loop
                    else do
                        reply <- case parseJson line of
                            Left e -> pure (renderJson (Object [("panic", Str ("invalid JSON request: " ++ e))]))
                            Right request -> do
                                r <- try (evaluate (forceString (renderJson (handle subjects request))))
                                pure $ case r of
                                    Right text -> text
                                    Left (e :: SomeException) -> renderJson (Object [("panic", Str (displayException e))])
                        putStrLn reply
                        loop
    forceString s = length s `seq` s
